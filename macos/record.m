#import <AppKit/AppKit.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import "recording/controls.h"

// 采集与生命周期桥接。所有 AppKit 控件由主线程上的 controls 独立持有。
API_AVAILABLE(macos(12.3))
@interface SKRecording : NSObject <SCStreamDelegate, SCStreamOutput>
@property(strong) SnapKitRecordingControls *controls;
@property(strong) SCStream *stream;
@property CVPixelBufferRef frame;
@property uint32_t display;
@property NSRect rect,screenFrame;
@property CGFloat scale;
@property BOOL cursor;
@property(atomic) BOOL failed,stopped;
@end

static NSScreen *recordScreen(uint32_t display){
    for(NSScreen *s in NSScreen.screens) if([s.deviceDescription[@"NSScreenNumber"] unsignedIntValue]==display)return s;
    return nil;
}

@implementation SKRecording
- (void)begin {
    NSSet<NSNumber *> *ids = [self.controls overlayWindowIDs];
    NSInteger statusID = [self.controls statusWindowID];
    __weak SKRecording *weak=self;
    [SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:NO completionHandler:^(SCShareableContent *content,NSError *error){
        SKRecording *owner=weak;
        if(!owner||owner.stopped)return;
        SCDisplay *target=nil;
        for(SCDisplay *d in content.displays)if(d.displayID==owner.display)target=d;
        NSMutableArray *excluded=[NSMutableArray array];
        for(SCWindow *w in content.windows)if([ids containsObject:@(w.windowID)])[excluded addObject:w];
        if(error||!target||excluded.count!=ids.count){owner.failed=YES;return;}
        if(statusID>0)for(SCWindow *w in content.windows)if(w.windowID==statusID)[excluded addObject:w];
        SCContentFilter *filter=[[SCContentFilter alloc] initWithDisplay:target excludingWindows:excluded];
        SCStreamConfiguration *config=[SCStreamConfiguration new];
        config.sourceRect=owner.rect; config.width=llround(owner.rect.size.width*owner.scale);config.height=llround(owner.rect.size.height*owner.scale);
        config.showsCursor=owner.cursor;config.minimumFrameInterval=CMTimeMake(1,30);config.queueDepth=3;
        config.pixelFormat=kCVPixelFormatType_32BGRA; config.colorSpaceName=kCGColorSpaceSRGB;
        SCStream *stream=[[SCStream alloc] initWithFilter:filter configuration:config delegate:owner];
        dispatch_queue_t queue=dispatch_queue_create("snapkit.record.frames",DISPATCH_QUEUE_SERIAL);
        if(![stream addStreamOutput:owner type:SCStreamOutputTypeScreen sampleHandlerQueue:queue error:nil]){owner.failed=YES;return;}
        @synchronized(owner){
            if(owner.stopped)return;
            owner.stream=stream;
            [stream startCaptureWithCompletionHandler:^(NSError *e){if(e)weak.failed=YES;}];
        }
    }];
}
- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
    if(self.stopped)return;
    if([error.domain isEqualToString:SCStreamErrorDomain] && error.code==SCStreamErrorUserStopped){
        dispatch_async(dispatch_get_main_queue(),^{
            if(self.stopped)return;
            [self.controls systemStopped];
        });
    }else self.failed=YES;
}
- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sample ofType:(SCStreamOutputType)type {
    if(type!=SCStreamOutputTypeScreen||!CMSampleBufferIsValid(sample))return;
    NSArray *info=(__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(sample,false);
    NSNumber *status=[info.firstObject objectForKey:SCStreamFrameInfoStatus];
    if(!status||status.integerValue!=SCFrameStatusComplete)return;
    CVPixelBufferRef pixel=CMSampleBufferGetImageBuffer(sample);
    if(!pixel)return;
    @synchronized(self){if(_stream!=stream||self.stopped)return;if(_frame)CVPixelBufferRelease(_frame);_frame=CVPixelBufferRetain(pixel);}
}
- (void)stop {
    @synchronized(self){
        self.stopped=YES;
        if(_frame){CVPixelBufferRelease(_frame);_frame=NULL;}
        [_stream stopCaptureWithCompletionHandler:nil];_stream=nil;
    }
}
@end

bool sk_rec_supported(void){if(@available(macOS 12.3,*))return YES;return NO;}
void *sk_rec_new(uint32_t display,uint32_t x,uint32_t y,uint32_t w,uint32_t h,double scale,bool cursor,bool zh,void *target,SKRecordCommand command){
    if(@available(macOS 12.3,*)){
        __block void *ptr=NULL;
        dispatch_sync(dispatch_get_main_queue(),^{
            NSScreen *screen=recordScreen(display);if(!screen||screen.backingScaleFactor!=scale)return;
            SKRecording *r=[SKRecording new]; r.display=display;r.scale=scale;r.cursor=cursor;r.screenFrame=screen.frame;
            r.rect=NSMakeRect(x/scale,y/scale,w/scale,h/scale);
            r.controls=[[SnapKitRecordingControls alloc] initWithChinese:zh target:target command:command];
            NSRect selected=NSMakeRect(NSMinX(screen.frame)+NSMinX(r.rect), NSMaxY(screen.frame)-NSMaxY(r.rect),
                                       NSWidth(r.rect), NSHeight(r.rect));
            [r.controls openOnScreen:screen selection:selected];
            ptr=(__bridge_retained void *)r;
        });return ptr;
    }return NULL;
}
void sk_rec_start(void *ptr){if(@available(macOS 12.3,*))dispatch_sync(dispatch_get_main_queue(),^{[(__bridge SKRecording *)ptr begin];});}
int sk_rec_update(void *ptr, SKRecordStatus status){
    if(@available(macOS 12.3,*)){
        __block int result=0;
        dispatch_sync(dispatch_get_main_queue(),^{
            SKRecording *r=(__bridge SKRecording *)ptr;
            NSScreen *screen=recordScreen(r.display);
            if(r.failed || !screen || screen.backingScaleFactor!=r.scale || !NSEqualRects(screen.frame,r.screenFrame)){result=-1;return;}
            [r.controls update:status onScreen:screen];
        });return result;
    }return -1;
}
int sk_rec_next(void *ptr,uint8_t *dst,uint32_t w,uint32_t h){
    if(@available(macOS 12.3,*)){
        SKRecording *r=(__bridge SKRecording *)ptr;
        if(r.failed)return -1;
        CVPixelBufferRef buf;
        @synchronized(r){buf=r.frame;r.frame=NULL;}
        if(!buf)return 0;
        extern bool sk_scroll_copy(void *,uint8_t *,uint32_t,uint32_t);
        bool ok=CVPixelBufferGetPixelFormatType(buf)==kCVPixelFormatType_32BGRA && sk_scroll_copy(buf,dst,w,h);
        CVPixelBufferRelease(buf);return ok?1:-1;
    }return -1;
}
void sk_rec_stop(void *ptr){if(@available(macOS 12.3,*)){@autoreleasepool{[(__bridge SKRecording *)ptr stop];}}}
void sk_rec_free(void *ptr){
    sk_rec_stop(ptr);
    if(@available(macOS 12.3,*))dispatch_sync(dispatch_get_main_queue(),^{
        SKRecording *r=CFBridgingRelease(ptr);
        [r.controls close];
    });
}
