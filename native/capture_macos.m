#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <VideoToolbox/VideoToolbox.h>
#import <CoreGraphics/CoreGraphics.h>
#import <Security/Security.h>
#import <mach/mach_time.h>
#include "capture.h"

int precy_signing_adhoc(void) {
    SecCodeRef code=NULL; SecStaticCodeRef disk=NULL; CFDictionaryRef information=NULL;
    int result=-1;
    if(SecCodeCopySelf(kSecCSDefaultFlags,&code)==errSecSuccess&&
       SecCodeCopyStaticCode(code,kSecCSDefaultFlags,&disk)==errSecSuccess&&
       SecCodeCopySigningInformation(disk,kSecCSSigningInformation,&information)==errSecSuccess){
        CFNumberRef flags=CFDictionaryGetValue(information,kSecCodeInfoFlags);int32_t value=0;
        if(flags&&CFGetTypeID(flags)==CFNumberGetTypeID()&&CFNumberGetValue(flags,kCFNumberSInt32Type,&value))result=(value&kSecCodeSignatureAdhoc)!=0;
    }
    if(information)CFRelease(information);if(disk)CFRelease(disk);if(code)CFRelease(code);
    return result;
}

@interface PrecyEncodedFrame : NSObject
@property NSData *data;
@property uint64_t captured;
@property uint64_t encoded;
@property BOOL key;
@end
@implementation PrecyEncodedFrame
@end

@interface PrecyCapture : NSObject <SCStreamOutput, SCStreamDelegate>
@property SCStream *stream;
@property dispatch_queue_t queue;
@property NSLock *lock;
@property NSMutableArray<PrecyEncodedFrame *> *frames;
@property NSString *failure;
@property VTCompressionSessionRef encoder;
@property uint32_t width;
@property uint32_t height;
@property uint32_t fps;
@property uint32_t bitrate;
@property uint32_t display;
@property uint32_t maxWidth;
@property uint32_t maxHeight;
@property uint32_t nativeWidth;
@property uint32_t nativeHeight;
@property NSInteger pending;
@property BOOL ready;
@property BOOL stopped;
@property BOOL hardware;
@property BOOL starting;
@property double lastModeCheck;
@property double lastKeyFrame;
@property id activity;
- (void)begin;
- (void)finish;
- (void)encoded:(CMSampleBufferRef)sample status:(OSStatus)status;
@end

static void precy_encoded(void *context, void *frame, OSStatus status, VTEncodeInfoFlags flags, CMSampleBufferRef sample) {
    (void)frame; (void)flags;
    @autoreleasepool { [(__bridge PrecyCapture *)context encoded:sample status:status]; }
}

@implementation PrecyCapture
- (instancetype)init {
    if ((self = [super init])) {
        _queue = dispatch_queue_create("app.precy.capture", DISPATCH_QUEUE_SERIAL);
        _lock = [NSLock new];
        _frames = [NSMutableArray new];
    }
    return self;
}
- (void)fail:(NSString *)message {
    [self.lock lock]; self.failure = message; self.ready = NO; [self.lock unlock];
}
- (void)begin {
    self.activity = [NSProcessInfo.processInfo beginActivityWithOptions:NSActivityUserInitiatedAllowingIdleSystemSleep | NSActivityLatencyCritical reason:@"Precy display streaming"];
    [SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:YES completionHandler:^(SCShareableContent *content, NSError *error) {
        dispatch_async(self.queue, ^{
            if (self.stopped) return;
            if (error || !content.displays.count) { [self fail:@"Screen recording access is required, or no display is available."]; return; }
            SCDisplay *selected = nil;
            for (SCDisplay *display in content.displays) {
                if (display.displayID == (self.display ?: CGMainDisplayID())) selected = display;
            }
            if (!selected) { [self fail:@"The selected display is no longer available. Choose another display before sharing."]; return; }
            CGDisplayModeRef mode = CGDisplayCopyDisplayMode(selected.displayID);
            self.display = selected.displayID;
            if (!mode) { [self fail:@"Cannot inspect the selected display mode."]; return; }
            self.width = (uint32_t)CGDisplayModeGetPixelWidth(mode) & ~1u;
            self.height = (uint32_t)CGDisplayModeGetPixelHeight(mode) & ~1u;
            self.nativeWidth = self.width; self.nativeHeight = self.height;
            if (self.maxWidth && self.maxHeight) {
                double scale = MIN(1.0, MIN((double)self.maxWidth/self.width, (double)self.maxHeight/self.height));
                self.width = MAX(2u, (uint32_t)(self.width*scale) & ~1u);
                self.height = MAX(2u, (uint32_t)(self.height*scale) & ~1u);
            }
            if (mode) CGDisplayModeRelease(mode);
            if (!self.width || !self.height || self.width > 8192 || self.height > 8192) {
                [self fail:@"Display resolution is unsupported by this capture pipeline."]; return;
            }
            // Use the stable real-time encoder path. Low-latency rate control
            // can accept this display mode while never producing output.
            NSDictionary *spec = @{(__bridge NSString *)kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder:@YES};
            OSStatus result = VTCompressionSessionCreate(kCFAllocatorDefault, self.width, self.height, kCMVideoCodecType_H264, (__bridge CFDictionaryRef)spec, NULL, NULL, precy_encoded, (__bridge void *)self, &_encoder);
            if (result != noErr) { [self fail:@"VideoToolbox could not create an H.264 encoder for this display."]; return; }
            if (VTSessionSetProperty(self.encoder,kVTCompressionPropertyKey_RealTime,kCFBooleanTrue) != noErr ||
                VTSessionSetProperty(self.encoder,kVTCompressionPropertyKey_AllowFrameReordering,kCFBooleanFalse) != noErr ||
                VTSessionSetProperty(self.encoder,kVTCompressionPropertyKey_ProfileLevel,kVTProfileLevel_H264_High_AutoLevel) != noErr ||
                VTSessionSetProperty(self.encoder,kVTCompressionPropertyKey_AverageBitRate,(__bridge CFNumberRef)@(self.bitrate)) != noErr ||
                VTSessionSetProperty(self.encoder,kVTCompressionPropertyKey_ExpectedFrameRate,(__bridge CFNumberRef)@(self.fps)) != noErr) {
                [self fail:@"The encoder rejected the requested low-latency configuration. Try a lower frame rate or resolution."]; return;
            }
            // These are optional encoder hints. Periodic forced IDRs below do
            // not depend on GOP-property support in low-latency rate control.
            VTSessionSetProperty(self.encoder,kVTCompressionPropertyKey_MaxFrameDelayCount,(__bridge CFNumberRef)@1);
            VTSessionSetProperty(self.encoder,kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality,kCFBooleanTrue);
            CFTypeRef accelerated = NULL;
            VTSessionCopyProperty(self.encoder,kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder,NULL,&accelerated);
            self.hardware = accelerated && CFEqual(accelerated,kCFBooleanTrue);
            if (accelerated) CFRelease(accelerated);
            if (VTCompressionSessionPrepareToEncodeFrames(self.encoder) != noErr) { [self fail:@"The encoder rejected the requested video mode."]; return; }
            SCStreamConfiguration *config = [SCStreamConfiguration new];
            config.width = self.width; config.height = self.height;
            config.minimumFrameInterval = CMTimeMake(1,self.fps);
            config.queueDepth = 3; config.showsCursor = YES;
            config.pixelFormat = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
            if (@available(macOS 14.0,*)) config.captureResolution = SCCaptureResolutionBest;
            SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:selected excludingWindows:@[]];
            self.stream = [[SCStream alloc] initWithFilter:filter configuration:config delegate:self];
            NSError *attach = nil;
            if (![self.stream addStreamOutput:self type:SCStreamOutputTypeScreen sampleHandlerQueue:self.queue error:&attach]) { [self fail:@"Could not attach the native display stream."]; return; }
            self.starting = YES;
            [self.stream startCaptureWithCompletionHandler:^(NSError *startError) {
                dispatch_async(self.queue, ^{
                    self.starting = NO;
                    if (self.stopped) {
                        [self.stream stopCaptureWithCompletionHandler:^(NSError *error) {(void)error;dispatch_async(self.queue, ^{[self finish];});}];
                    } else {
                        [self.lock lock]; self.ready = !startError; [self.lock unlock];
                        if (startError) [self fail:@"ScreenCaptureKit could not start. Check Screen Recording permission."];
                    }
                });
            }];
        });
    }];
}
- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
    [self fail:@"The system stopped display capture. Restart sharing to recover."];
}
- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sample ofType:(SCStreamOutputType)type {
    if (self.stopped || type != SCStreamOutputTypeScreen || !self.encoder || !CMSampleBufferIsValid(sample)) return;
    NSArray *attachments = (__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(sample,false);
    NSNumber *state = [attachments.firstObject objectForKey:SCStreamFrameInfoStatus];
    if (state && state.integerValue != SCFrameStatusComplete && state.integerValue != SCFrameStatusStarted) return;
    CVPixelBufferRef image = CMSampleBufferGetImageBuffer(sample);
    if (!image) return;
    [self.lock lock];
    // Apply backpressure BEFORE encoding; never drop dependent encoded frames.
    if (self.pending >= 2) { [self.lock unlock]; return; }
    self.pending++; [self.lock unlock];
    double now=NSProcessInfo.processInfo.systemUptime;
    NSDictionary *options=nil;
    if(now-self.lastKeyFrame>=1){options=@{(__bridge NSString *)kVTEncodeFrameOptionKey_ForceKeyFrame:@YES};self.lastKeyFrame=now;}
    OSStatus result = VTCompressionSessionEncodeFrame(self.encoder,image,CMSampleBufferGetPresentationTimeStamp(sample),CMTimeMake(1,self.fps),(__bridge CFDictionaryRef)options,NULL,NULL);
    if (result != noErr) { [self.lock lock]; self.pending--; [self.lock unlock]; [self fail:@"VideoToolbox failed to encode a captured frame."]; }
}
- (void)encoded:(CMSampleBufferRef)sample status:(OSStatus)status {
    if (status != noErr || !sample || !CMSampleBufferDataIsReady(sample)) {
        [self.lock lock]; self.pending--; [self.lock unlock]; return;
    }
    NSArray *attachments = (__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(sample,false);
    BOOL key = ![attachments.firstObject[(__bridge NSString *)kCMSampleAttachmentKey_NotSync] boolValue];
    NSMutableData *data = [NSMutableData new];
    const uint8_t start[] = {0,0,0,1};
    if (key) {
        CMFormatDescriptionRef format = CMSampleBufferGetFormatDescription(sample);
        for (size_t index = 0; index < 2; index++) {
            const uint8_t *bytes = NULL; size_t length = 0;
            if (CMVideoFormatDescriptionGetH264ParameterSetAtIndex(format,index,&bytes,&length,NULL,NULL) == noErr) {
                [data appendBytes:start length:4]; [data appendBytes:bytes length:length];
            }
        }
    }
    CMBlockBufferRef block = CMSampleBufferGetDataBuffer(sample);
    size_t length = CMBlockBufferGetDataLength(block);
    if (length > 8*1024*1024) { [self.lock lock];self.pending--;[self.lock unlock];[self fail:@"Encoded frame exceeds the bounded video queue limit."];return; }
    NSMutableData *avcc = [NSMutableData dataWithLength:length];
    BOOL valid = length <= 8*1024*1024 && CMBlockBufferCopyDataBytes(block,0,length,avcc.mutableBytes) == noErr;
    for (size_t offset = 0; valid && offset < length;) {
        if (offset + 4 > length) { valid = NO; break; }
        uint32_t size; memcpy(&size,(const uint8_t *)avcc.bytes+offset,4); size = CFSwapInt32BigToHost(size); offset += 4;
        if (!size || size > length-offset) { valid = NO; break; }
        [data appendBytes:start length:4]; [data appendBytes:(const uint8_t *)avcc.bytes+offset length:size]; offset += size;
    }
    mach_timebase_info_data_t timebase; mach_timebase_info(&timebase);
    double now = (double)mach_absolute_time()*timebase.numer/timebase.denom/1e9;
    double captured = CMTimeGetSeconds(CMSampleBufferGetPresentationTimeStamp(sample));
    PrecyEncodedFrame *frame = [PrecyEncodedFrame new]; frame.data = data; frame.key = key;
    if (isfinite(captured) && now >= captured && now-captured < 10) {
        frame.encoded = (uint64_t)((now-captured)*1e6);
        frame.captured = (uint64_t)((NSDate.date.timeIntervalSince1970-(now-captured))*1e6);
    }
    [self.lock lock];
    if (valid && !self.stopped) [self.frames addObject:frame]; else self.pending--;
    [self.lock unlock];
}
- (void)finish {
    if (self.encoder) {
        VTCompressionSessionCompleteFrames(self.encoder,kCMTimeInvalid);
        VTCompressionSessionInvalidate(self.encoder); CFRelease(self.encoder); self.encoder = NULL;
    }
    [self.stream removeStreamOutput:self type:SCStreamOutputTypeScreen error:NULL]; self.stream = nil;
    if (self.activity) { [NSProcessInfo.processInfo endActivity:self.activity]; self.activity = nil; }
    [self.lock lock]; [self.frames removeAllObjects]; self.ready = NO; [self.lock unlock];
}
@end

int precy_capture_permission(int request) {
    return request ? CGRequestScreenCaptureAccess() : CGPreflightScreenCaptureAccess();
}
void *precy_capture_start(uint32_t fps,uint32_t bitrate,uint32_t display) {
    if (fps < 1 || fps > 144 || bitrate < 1000000 || bitrate > 500000000) return NULL;
    if (!CGPreflightScreenCaptureAccess()) CGRequestScreenCaptureAccess();
    PrecyCapture *capture = [PrecyCapture new]; capture.fps = fps; capture.bitrate = bitrate; capture.display = display;
    [capture begin]; return (__bridge_retained void *)capture;
}
void *precy_capture_start_scaled(uint32_t fps,uint32_t bitrate,uint32_t display,uint32_t width,uint32_t height) {
    if (fps < 1 || fps > 144 || bitrate < 1000000 || bitrate > 500000000 || width > 8192 || height > 8192) return NULL;
    if (!CGPreflightScreenCaptureAccess()) CGRequestScreenCaptureAccess();
    PrecyCapture *capture = [PrecyCapture new]; capture.fps=fps; capture.bitrate=bitrate; capture.display=display;
    capture.maxWidth=width; capture.maxHeight=height;
    [capture begin]; return (__bridge_retained void *)capture;
}
int precy_capture_status(void *handle,char *error,size_t capacity,int *hardware) {
    PrecyCapture *capture = (__bridge PrecyCapture *)handle;
    double now = NSDate.date.timeIntervalSince1970;
    if (capture.width && now-capture.lastModeCheck > 1) {
        capture.lastModeCheck=now;
        CGDisplayModeRef mode=CGDisplayCopyDisplayMode(capture.display);
        if (!mode || (CGDisplayModeGetPixelWidth(mode)&~1u)!=capture.nativeWidth || (CGDisplayModeGetPixelHeight(mode)&~1u)!=capture.nativeHeight) {
            [capture fail:@"Display configuration changed. Reconnecting capture at the new resolution."];
        }
        if(mode)CGDisplayModeRelease(mode);
    }
    [capture.lock lock];
    if (error && capacity) { snprintf(error,capacity,"%s",capture.failure.UTF8String ?: ""); }
    if (hardware) *hardware = capture.hardware;
    int state = capture.failure ? -1 : capture.ready ? 1 : 0;
    [capture.lock unlock]; return state;
}
int precy_capture_take(void *handle,PrecyVideoFrame *output) {
    PrecyCapture *capture = (__bridge PrecyCapture *)handle;
    [capture.lock lock];
    PrecyEncodedFrame *frame = capture.frames.firstObject;
    if (frame) {
        output->owner = (__bridge_retained void *)frame.data; output->data = frame.data.bytes; output->length = frame.data.length;
        output->captured_us = frame.captured; output->encoded_us = frame.encoded; output->keyframe = frame.key;
        output->width = capture.width; output->height = capture.height;
        output->display_id = capture.display;
        [capture.frames removeObjectAtIndex:0]; capture.pending--;
    }
    [capture.lock unlock]; return frame ? 1 : 0;
}
void precy_capture_release(void *owner) { if (owner) CFRelease(owner); }
void precy_capture_stop(void *handle) {
    PrecyCapture *capture = (__bridge_transfer PrecyCapture *)handle;
    [capture.lock lock]; capture.stopped = YES; capture.ready = NO; [capture.lock unlock];
    dispatch_async(capture.queue, ^{
        if (capture.starting) return; // start completion performs the stop.
        if (capture.stream) {
            [capture.stream stopCaptureWithCompletionHandler:^(NSError *error) { (void)error;dispatch_async(capture.queue, ^{ [capture finish]; }); }];
        } else [capture finish];
    });
}
