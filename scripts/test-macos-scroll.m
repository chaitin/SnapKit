// 仅对当前进程生成的窗口取帧。无需读取桌面或请求录屏权限。
#import "../macos/panel.m"
#include <assert.h>
void sk_input(uint64_t serial,size_t index,int kind,double x,double y,const char *text) {}

API_AVAILABLE(macos(14.4))
static void testSource(SnapKitScrollPanel *panel,void *raw,SCContentFilter *filter,BOOL fallback) {
    SnapKitRegionStream *source=[SnapKitRegionStream new];
    panel.source=source;
    if(fallback) {
        SCStreamConfiguration *config=[SCStreamConfiguration new];
        config.width=320;config.height=240;config.pixelFormat=kCVPixelFormatType_32BGRA;
        config.showsCursor=NO;config.ignoreShadowsSingleWindow=YES;
        source.filter=filter;source.configuration=config;
        [source startFailed:SKStart error:[NSError errorWithDomain:SCStreamErrorDomain code:SCStreamErrorFailedToStart userInfo:nil]];
        assert(source.singleMode);
    } else {
        [source startFilter:filter rect:NSMakeRect(0,0,320,240) pixels:NSMakeSize(320,240)];
    }
    uint32_t wheel=0;
    int state=0;
    void *frame=NULL;
    CFTimeInterval until=CACurrentMediaTime()+6;
    while (!frame && state>=0 && CACurrentMediaTime()<until) {
        sk_drain();
        frame=sk_scroll_take(raw,&wheel,&state,false);
    }
    fprintf(stderr,"兼容模式=%d，状态=%d，错误码=%ld\n",source.singleMode,state,(long)source.errorCode);
    assert(frame);
    if(fallback)assert(source.singleMode);
    uint8_t *pixels=malloc(320*240*4);
    assert(sk_scroll_copy(frame,pixels,320,240));
    sk_scroll_release(frame);
    size_t n=(120*320+160)*4;
    assert(pixels[n+1]>pixels[n] && pixels[n+2]>pixels[n+1] && pixels[n+3]==255);
    free(pixels);
    [source stop];
}

int main(void){ @autoreleasepool {
    if(@available(macOS 14.4,*)) {
        sk_release(sk_layer());
        NSScreen *screen=NSScreen.mainScreen;
        void *layer=NULL;
        void *raw=sk_create(1,0,[screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue],&layer);
        NSPanel *overlay=(__bridge NSPanel *)raw;
        NSRect area=NSMakeRect(80,180,320,240);
        NSPanel *fixture=[[NSPanel alloc] initWithContentRect:area styleMask:NSWindowStyleMaskBorderless backing:NSBackingStoreBuffered defer:NO];
        fixture.releasedWhenClosed=NO;fixture.hasShadow=NO;
        fixture.backgroundColor=[NSColor colorWithSRGBRed:0.2 green:0.5 blue:0.8 alpha:1];
        [fixture orderFront:nil];
        SnapKitScrollPanel *panel=makeScrollPanel((id)overlay.contentView,screen,area,NO,NO);
        assert(!panel.editButton.toolTip && !panel.editButton.title.length && panel.editButton.image);
        assert(panel.finishButton.image && !panel.finishButton.toolTip);
        NSView *back=[panel.actionStrip viewWithTag:Back];
        assert(back && NSMaxX(panel.editButton.frame)<NSMinX(back.frame));
        assert(NSMaxX(back.frame)==NSMinX(panel.finishButton.frame));
        NSPoint anchor=panel.frame.origin;
        NSSize sizes[]={NSMakeSize(219,688),NSMakeSize(100,900),NSMakeSize(368,88)};
        for(int i=0;i<3;i++) {
            [panel fitPreview:sizes[i]];
            assert(NSEqualPoints(panel.frame.origin,anchor));
            assert(NSContainsRect(panel.contentView.bounds,panel.preview.frame));
            assert(NSMinY(panel.preview.frame)>NSMaxY(panel.actionStrip.frame));
            assert(NSMaxY(panel.preview.frame)<NSMinY(panel.badge.frame));
            assert(NSEqualRects(panel.thumbnail.frame,NSInsetRect(panel.preview.bounds,2,2)));
            assert(fabs(NSWidth(panel.thumbnail.frame)-NSHeight(panel.thumbnail.frame)*sizes[i].width/sizes[i].height)<3);
        }
        __block SCWindow *only=nil;
        [SCShareableContent getCurrentProcessShareableContentWithCompletionHandler:^(SCShareableContent *content,NSError *error){
            dispatch_async(dispatch_get_main_queue(),^{
                for(SCWindow *w in content.windows) if(w.windowID==fixture.windowNumber)only=w;
            });
        }];
        CFTimeInterval until=CACurrentMediaTime()+3;
        while(!only && CACurrentMediaTime()<until)sk_drain();
        assert(only);
        SCContentFilter *filter=[[SCContentFilter alloc] initWithDesktopIndependentWindow:only];
        testSource(panel,raw,filter,NO);
        testSource(panel,raw,filter,YES);
        SnapKitRegionStream *blocked=[SnapKitRegionStream new];panel.source=blocked;
        blocked.filter=filter;blocked.configuration=[SCStreamConfiguration new];
        [blocked startFailed:SKStart error:[NSError errorWithDomain:SCStreamErrorDomain code:SCStreamErrorUserDeclined userInfo:nil]];
        assert(!blocked.singleMode && blocked.stopped && blocked.errorCode==-3801);
        sk_scroll_status(raw,"检查屏幕录制权限",240,NO,NO,NO,NO,NULL,0,0);
        assert(!panel.resumeButton.hidden && panel.resumeButton.image && !panel.resumeButton.toolTip);
        assert(NSContainsRect(panel.badge.bounds,panel.resumeButton.frame));
        assert(panel.finishButton.enabled && panel.editButton.enabled);
        sk_end_tools(raw);
        panel=makeScrollPanel((id)overlay.contentView,screen,area,YES,YES);
        assert([panel.editButton.toolTip isEqualToString:@"Annotate"]);
        assert([panel.finishButton.toolTip hasPrefix:@"Finish"]);
        [fixture close];sk_close(raw);
        puts("自动取帧、故障降级、拒绝授权不重开、错误面板检查通过");
    } else {return 77;}
    return 0;
}}
