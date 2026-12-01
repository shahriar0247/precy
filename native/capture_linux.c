#include "capture.h"
#include <gst/gst.h>
#include <gst/app/gstappsink.h>
#include <pthread.h>
#include <stdlib.h>
#include <stdio.h>
#include <string.h>
#include <time.h>

typedef struct {
    GstSample *sample;
    GstMapInfo map;
    uint64_t captured,encoded;
    uint32_t width,height,key;
} VideoFrame;
typedef struct {
    GstElement *pipeline;
    GstBus *bus;
    pthread_mutex_t mutex;
    pthread_cond_t space;
    VideoFrame *frames[3];
    unsigned count;
    int stopped,ready,hardware;
    char error[512];
} Capture;

static int has_element(const char *name) {
    GstElementFactory *factory=gst_element_factory_find(name);
    if (!factory) return 0;
    gst_object_unref(factory);return 1;
}
static void initialize(void) {
    static gsize initialized=0;
    if (g_once_init_enter(&initialized)) {gst_init(NULL,NULL);g_once_init_leave(&initialized,1);}
}
void precy_capture_release(void *owner) {
    VideoFrame *frame=owner;if(!frame)return;
    gst_buffer_unmap(gst_sample_get_buffer(frame->sample),&frame->map);
    gst_sample_unref(frame->sample);free(frame);
}
static GstFlowReturn sample_ready(GstAppSink *sink,gpointer opaque) {
    Capture *capture=opaque;
    GstSample *sample=gst_app_sink_pull_sample(sink);
    if(!sample)return GST_FLOW_EOS;
    GstBuffer *buffer=gst_sample_get_buffer(sample);
    if(gst_buffer_get_size(buffer)>8*1024*1024) {
        pthread_mutex_lock(&capture->mutex);snprintf(capture->error,sizeof capture->error,"Encoded frame exceeds the video queue limit");pthread_mutex_unlock(&capture->mutex);
        gst_sample_unref(sample);return GST_FLOW_ERROR;
    }
    VideoFrame *frame=calloc(1,sizeof *frame);
    if(!frame){gst_sample_unref(sample);return GST_FLOW_ERROR;}
    frame->sample=sample;
    if(!gst_buffer_map(buffer,&frame->map,GST_MAP_READ)){gst_sample_unref(sample);free(frame);return GST_FLOW_ERROR;}
    int width=0,height=0;
    GstStructure *format=gst_caps_get_structure(gst_sample_get_caps(sample),0);
    gst_structure_get_int(format,"width",&width);gst_structure_get_int(format,"height",&height);
    frame->width=width;frame->height=height;frame->key=!GST_BUFFER_FLAG_IS_SET(buffer,GST_BUFFER_FLAG_DELTA_UNIT);
    GstClock *clock=gst_element_get_clock(capture->pipeline);
    GstClockTime base=gst_element_get_base_time(capture->pipeline),pts=GST_BUFFER_PTS(buffer);
    GstClockTime now=clock?gst_clock_get_time(clock):GST_CLOCK_TIME_NONE;
    if(clock)gst_object_unref(clock);
    if(GST_CLOCK_TIME_IS_VALID(now)&&GST_CLOCK_TIME_IS_VALID(pts)&&now>=base+pts&&now-base-pts<10*GST_SECOND){
        struct timespec realtime;clock_gettime(CLOCK_REALTIME,&realtime);
        frame->encoded=(now-base-pts)/1000;
        frame->captured=(uint64_t)realtime.tv_sec*1000000+realtime.tv_nsec/1000-frame->encoded;
    }
    pthread_mutex_lock(&capture->mutex);
    // Blocking here backpressures the encoder. Only the RAW input queue leaks.
    while(capture->count==3&&!capture->stopped)pthread_cond_wait(&capture->space,&capture->mutex);
    if(capture->stopped){pthread_mutex_unlock(&capture->mutex);precy_capture_release(frame);return GST_FLOW_FLUSHING;}
    capture->frames[capture->count++]=frame;capture->ready=1;
    pthread_mutex_unlock(&capture->mutex);return GST_FLOW_OK;
}

void *precy_capture_start_pipewire(uint32_t fps,uint32_t bitrate,int fd,uint32_t node) {
    initialize();
    Capture *capture=calloc(1,sizeof *capture);
    if(!capture)return NULL;
    pthread_mutex_init(&capture->mutex,NULL);pthread_cond_init(&capture->space,NULL);
    if(fps<1||fps>144||bitrate<1000000||bitrate>500000000||fd<0){snprintf(capture->error,sizeof capture->error,"Invalid capture settings");return capture;}
    if(!has_element("pipewiresrc")||!has_element("h264parse")){snprintf(capture->error,sizeof capture->error,"Install GStreamer PipeWire and H.264 parser plugins");return capture;}
    char encoder[512];
    if(has_element("vah264enc")&&has_element("vapostproc")) {
        capture->hardware=1;
        snprintf(encoder,sizeof encoder,"vapostproc ! video/x-raw(memory:VAMemory),format=NV12 ! vah264enc bitrate=%u key-int-max=%u b-frames=0",bitrate/1000,fps);
    } else if(has_element("nvh264enc")&&has_element("cudaupload")&&has_element("cudaconvert")) {
        capture->hardware=1;
        snprintf(encoder,sizeof encoder,"cudaupload ! cudaconvert ! video/x-raw(memory:CUDAMemory),format=NV12 ! nvh264enc bitrate=%u gop-size=%u bframes=0",bitrate/1000,fps);
    } else if(has_element("x264enc")) {
        snprintf(encoder,sizeof encoder,"videoconvert ! video/x-raw,format=NV12 ! x264enc bitrate=%u key-int-max=%u bframes=0 tune=zerolatency speed-preset=ultrafast",bitrate/1000,fps);
    } else {snprintf(capture->error,sizeof capture->error,"No supported H.264 encoder. Install a VA/NVENC hardware plugin or x264 fallback");return capture;}
    char pipeline[2048];
    snprintf(pipeline,sizeof pipeline,"pipewiresrc fd=%d path=%u max-buffers=3 ! queue max-size-buffers=2 max-size-bytes=0 max-size-time=0 leaky=downstream ! videorate drop-only=true ! video/x-raw,framerate=%u/1 ! %s ! h264parse config-interval=-1 ! video/x-h264,stream-format=byte-stream,alignment=au ! appsink name=precy_output sync=false max-buffers=2 drop=false",fd,node,fps,encoder);
    GError *error=NULL;
    capture->pipeline=gst_parse_launch(pipeline,&error);
    if(error||!capture->pipeline){snprintf(capture->error,sizeof capture->error,"Cannot configure capture pipeline: %s",error?error->message:"unknown error");if(error)g_error_free(error);return capture;}
    capture->bus=gst_element_get_bus(capture->pipeline);
    GstElement *sink=gst_bin_get_by_name(GST_BIN(capture->pipeline),"precy_output");
    GstAppSinkCallbacks callbacks={0};callbacks.new_sample=sample_ready;
    gst_app_sink_set_callbacks(GST_APP_SINK(sink),&callbacks,capture,NULL);gst_object_unref(sink);
    if(gst_element_set_state(capture->pipeline,GST_STATE_PLAYING)==GST_STATE_CHANGE_FAILURE)snprintf(capture->error,sizeof capture->error,"Native pipeline rejected the requested display mode; try a lower frame rate");
    return capture;
}
int precy_capture_status(void *handle,char *error,size_t capacity,int *hardware) {
    Capture *capture=handle;
    GstMessage *message=capture->bus?gst_bus_pop_filtered(capture->bus,GST_MESSAGE_ERROR|GST_MESSAGE_EOS):NULL;
    pthread_mutex_lock(&capture->mutex);
    if(message){
        if(GST_MESSAGE_TYPE(message)==GST_MESSAGE_ERROR){GError *failure=NULL;gst_message_parse_error(message,&failure,NULL);snprintf(capture->error,sizeof capture->error,"Capture pipeline stopped: %s",failure?failure->message:"unknown failure");if(failure)g_error_free(failure);}
        else snprintf(capture->error,sizeof capture->error,"Desktop ended display capture");
        gst_message_unref(message);
    }
    if(error&&capacity)snprintf(error,capacity,"%s",capture->error);
    if(hardware)*hardware=capture->hardware;
    int state=capture->error[0]?-1:capture->ready?1:0;
    pthread_mutex_unlock(&capture->mutex);return state;
}
int precy_capture_take(void *handle,PrecyVideoFrame *output) {
    Capture *capture=handle;pthread_mutex_lock(&capture->mutex);
    if(!capture->count){pthread_mutex_unlock(&capture->mutex);return 0;}
    VideoFrame *frame=capture->frames[0];
    memmove(capture->frames,capture->frames+1,(--capture->count)*sizeof capture->frames[0]);pthread_cond_signal(&capture->space);
    output->data=frame->map.data;output->length=frame->map.size;output->captured_us=frame->captured;output->encoded_us=frame->encoded;
    output->keyframe=frame->key;output->width=frame->width;output->height=frame->height;output->owner=frame;
    output->display_id=0;
    pthread_mutex_unlock(&capture->mutex);return 1;
}
void precy_capture_stop(void *handle) {
    Capture *capture=handle;if(!capture)return;
    pthread_mutex_lock(&capture->mutex);capture->stopped=1;pthread_cond_broadcast(&capture->space);pthread_mutex_unlock(&capture->mutex);
    if(capture->pipeline){gst_element_set_state(capture->pipeline,GST_STATE_NULL);gst_object_unref(capture->pipeline);}
    if(capture->bus)gst_object_unref(capture->bus);
    for(unsigned index=0;index<capture->count;index++)precy_capture_release(capture->frames[index]);
    pthread_cond_destroy(&capture->space);pthread_mutex_destroy(&capture->mutex);free(capture);
}
