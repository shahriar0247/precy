#pragma once
#include <stdint.h>
#include <stddef.h>
typedef struct {
    const uint8_t *data;
    size_t length;
    uint64_t captured_us;
    uint64_t encoded_us;
    uint32_t keyframe;
    uint32_t width;
    uint32_t height;
    uint32_t display_id;
    void *owner;
} PrecyVideoFrame;
void *precy_capture_start(uint32_t fps, uint32_t bitrate, uint32_t display);
int precy_capture_permission(int request);
int precy_capture_status(void *capture, char *error, size_t capacity, int *hardware);
int precy_capture_take(void *capture, PrecyVideoFrame *frame);
void precy_capture_release(void *owner);
void precy_capture_stop(void *capture);
