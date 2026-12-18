// 默认只取本进程窗口。--display 仅供已授权的隔离测试桌面显式运行。
#import "../macos/panel.m"
#import <QuartzCore/CATransaction.h>
#ifdef NDEBUG
#error "遮罩和取帧验证依赖断言，测试请勿定义 NDEBUG"
#endif
#include <assert.h>
void sk_input(uint64_t serial,size_t index,int kind,double x,double y,const char *text) {}

// 用合成的负坐标屏幕和 2x 像素缓冲验证挖空、贴边和无选区的副屏。
static void testMaskPixels(void) {
    NSRect screen=NSMakeRect(-120,-40,120,80);
    CGColorSpaceRef space=CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef ctx=CGBitmapContextCreate(NULL,240,160,8,240*4,space,
        kCGImageAlphaPremultipliedLast|kCGBitmapByteOrder32Big);
    CGColorSpaceRelease(space);
    assert(ctx);
    CGContextScaleCTM(ctx,2,2);
    uint8_t (*pixels)[240][4]=CGBitmapContextGetData(ctx);
    [NSGraphicsContext saveGraphicsState];
    NSGraphicsContext.currentContext=[NSGraphicsContext graphicsContextWithCGContext:ctx flipped:NO];
    NSPanel *mask=scrollMask(screen,NSMakeRect(-104.5,-15.5,61,36));
    SnapKitScrollMaskView *view=(id)mask.contentView;
    assert(NSEqualRects(view.selection,NSMakeRect(15.5,24.5,61,36)));
    [view drawRect:view.bounds];
    // 位图从上往下存储，AppKit 坐标从下往上。选区首末像素都应透明。
    for (int y=0;y<160;y++) for (int x=0;x<240;x++) {
        uint8_t *p=pixels[159-y][x];
        if (x>=31 && x<153 && y>=49 && y<121) assert(p[3]==0);
        else if (x>=27 && x<157 && y>=45 && y<125) {
            assert(p[3]==255 && p[0]==0 && abs(p[1]-190)<=1 && abs(p[2]-124)<=1);
        } else assert(p[0]==0 && p[1]==0 && p[2]==0 && abs(p[3]-116)<=1);
    }
    view.selection=view.bounds;
    [view drawRect:view.bounds];
    assert(pixels[0][0][3]==255 && pixels[80][120][3]==0);
    view.selection=NSZeroRect;
    [view drawRect:view.bounds];
    assert(abs(pixels[0][0][3]-116)<=1 && abs(pixels[80][120][3]-116)<=1);
    [NSGraphicsContext restoreGraphicsState];
    CGContextRelease(ctx);
    [mask close];
}

static void checkMasks(SnapKitScrollPanel *panel,NSScreen *screen,NSRect area) {
    // 按实际屏幕位置比对，不依赖 NSScreen.screens 的枚举顺序，镜像帧只计一次。
    NSMutableSet<NSValue *> *expected=[NSMutableSet set];
    for (NSScreen *s in NSScreen.screens) [expected addObject:[NSValue valueWithRect:s.frame]];
    assert(panel.masks.count==expected.count);
    assert(NSEqualRects(panel.masks.firstObject.frame,screen.frame));
    assert(!panel.ignoresMouseEvents && panel.movableByWindowBackground);
    for (NSPanel *mask in panel.masks) {
        NSValue *frame=[NSValue valueWithRect:mask.frame];
        assert([expected containsObject:frame]);
        [expected removeObject:frame];
        assert(mask.visible && mask.ignoresMouseEvents && !mask.isKeyWindow);
        assert(!mask.opaque && !mask.hasShadow && mask.level<panel.level);
        SnapKitScrollMaskView *view=(id)mask.contentView;
        assert(NSEqualSizes(view.bounds.size,mask.frame.size));
        if (NSEqualRects(mask.frame,screen.frame)) {
            assert(NSEqualRects([mask convertRectToScreen:view.selection],area));
        } else assert(NSIsEmptyRect(view.selection));
    }
    assert(!expected.count);
}

// 有些运行器只返回暂停状态。单独用合成的完整帧覆盖视频流回调，不用降级结果代替。
API_AVAILABLE(macos(14.4))
static void testStreamCallback(SnapKitScrollPanel *panel,void *raw,SCContentFilter *filter) {
    SnapKitRegionStream *source=[SnapKitRegionStream new];
    panel.source=source;
    SCStream *stream=[[SCStream alloc] initWithFilter:filter configuration:[SCStreamConfiguration new] delegate:source];
    source.stream=stream;
    source.started=CACurrentMediaTime();
    CVPixelBufferRef pixel=NULL;
    assert(CVPixelBufferCreate(NULL,64,96,kCVPixelFormatType_32BGRA,NULL,&pixel)==kCVReturnSuccess);
    CMVideoFormatDescriptionRef description=NULL;
    assert(CMVideoFormatDescriptionCreateForImageBuffer(NULL,pixel,&description)==noErr);
    CMSampleTimingInfo timing={CMTimeMake(1,15),kCMTimeZero,kCMTimeInvalid};
    CMSampleBufferRef sample=NULL;
    assert(CMSampleBufferCreateReadyWithImageBuffer(NULL,pixel,description,&timing,&sample)==noErr);
    NSArray *attachments=(__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(sample,true);
    NSMutableDictionary *info=attachments.firstObject;
    info[SCStreamFrameInfoStatus]=@(SCFrameStatusSuspended);
    [source stream:stream didOutputSampleBuffer:sample ofType:SCStreamOutputTypeScreen];
    assert(!source.ready && !source.latest);
    info[SCStreamFrameInfoStatus]=@(SCFrameStatusComplete);
    [source stream:stream didOutputSampleBuffer:sample ofType:SCStreamOutputTypeScreen];
    uint32_t wheel=0;int state=0;
    void *frame=sk_scroll_take(raw,&wheel,&state,true);
    assert(state==1 && frame==pixel && !source.singleMode);
    sk_scroll_release(frame);
    source.stream=nil;
    [source stop];
    CFRelease(sample);CFRelease(description);CVPixelBufferRelease(pixel);
}

API_AVAILABLE(macos(14.4))
static void testSource(SnapKitScrollPanel *panel,void *raw,SCContentFilter *filter,BOOL fallback,NSPanel *fixture) {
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
    BOOL refreshed=NO;
    while (!frame && state>=0 && CACurrentMediaTime()<until) {
        sk_drain();
        if (!fallback && !refreshed && CACurrentMediaTime()>until-5.8) {
            // 触发一次真实的窗口刷新，静态内容在部分系统上只会收到暂停通知。
            fixture.backgroundColor=[NSColor colorWithSRGBRed:0.18 green:0.52 blue:0.81 alpha:1];
            [fixture display];
            refreshed=YES;
        }
        frame=sk_scroll_take(raw,&wheel,&state,false);
    }
    fprintf(stderr,"单窗口：请求%s，实际%s，状态=%d，错误码=%ld\n",fallback?"兼容采集":"视频流",
            source.singleMode?"兼容采集":"视频流",state,(long)source.errorCode);
    assert(frame);
    if(fallback) assert(source.singleMode);
    else if (source.singleMode) fprintf(stderr,"跳过单窗口视频流断言：系统自动降级，不计为视频流覆盖。\n");
    uint8_t *pixels=malloc(320*240*4);
    assert(sk_scroll_copy(frame,pixels,320,240));
    sk_scroll_release(frame);
    size_t n=(120*320+160)*4;
    assert(pixels[n+1]>pixels[n] && pixels[n+2]>pixels[n+1] && pixels[n+3]==255);
    free(pixels);
    [source stop];
}

// 仅显式 --display 模式调用。必须在已有授权的隔离桌面执行，像素只在内存中比较。
API_AVAILABLE(macos(14.4))
static void testDisplay(NSScreen *screen) {
    uint32_t display=[screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue];
    CGFloat scale=screen.backingScaleFactor;
    NSRect area=NSMakeRect(floor(NSMidX(screen.visibleFrame))-160,floor(NSMidY(screen.visibleFrame))-120,320,240);
    NSRect cover=NSInsetRect(area,-16,-16);
    assert(NSContainsRect(screen.visibleFrame,cover));
    NSPanel *fixture=[[NSPanel alloc] initWithContentRect:cover styleMask:NSWindowStyleMaskBorderless backing:NSBackingStoreBuffered defer:NO];
    fixture.releasedWhenClosed=NO;
    fixture.level=NSPopUpMenuWindowLevel-2;
    fixture.opaque=YES;
    fixture.backgroundColor=scrollColor(51,128,204);
    [fixture orderFrontRegardless];
    [fixture display];
    assert(fixture.visible && NSContainsRect(fixture.frame,area));
    void *layer=NULL;
    void *raw=sk_create(2,0,display,&layer);
    uint32_t w=NSWidth(area)*scale,h=NSHeight(area)*scale;
    bool started=sk_scroll_begin(raw,display,(NSMinX(area)-NSMinX(screen.frame))*scale,
                                (NSMaxY(screen.frame)-NSMaxY(area))*scale,w,h,false,false);
    assert(started);
    SnapKitScrollPanel *panel=scrollPanel(raw);
    checkMasks(panel,screen,area);
    // 原遮罩中心透明，即使过滤失效也可能通过。故意让两个浮层分别遮住选区左右两侧。
    NSView *mask=panel.masks.firstObject.contentView;
    NSView *marker=[[NSView alloc] initWithFrame:[panel.masks.firstObject convertRectFromScreen:area]];
    marker.wantsLayer=YES;
    marker.layer.backgroundColor=NSColor.redColor.CGColor;
    [mask addSubview:marker];
    [panel setFrameOrigin:NSMakePoint(NSMaxX(area)-NSWidth(panel.frame),NSMinY(area))];
    panel.backgroundColor=NSColor.redColor;
    [panel.masks.firstObject display];
    [panel display];
    [CATransaction flush];
    assert(panel.visible && NSIntersectsRect(area,panel.frame));
    SnapKitRegionStream *source=panel.source;
    uint8_t *data=malloc((size_t)w*h*4);
    assert(data);
    for (int single=0;single<2;single++) {
        if (single) {
            // 复用正式路径创建的过滤器和裁剪参数，不使用单窗口过滤器替代。
            SnapKitRegionStream *compat=[SnapKitRegionStream new];
            compat.filter=source.filter;
            compat.configuration=source.configuration;
            [source stop];
            source=compat;panel.source=compat;
            [source startFailed:SKStart error:[NSError errorWithDomain:SCStreamErrorDomain code:SCStreamErrorFailedToStart userInfo:nil]];
        }
        int state=0;uint32_t wheel=0;
        void *buffer=NULL;
        CFTimeInterval until=CACurrentMediaTime()+8;
        while (!buffer && state>=0 && CACurrentMediaTime()<until) {
            sk_drain();
            buffer=sk_scroll_take(raw,&wheel,&state,false);
        }
        assert(buffer && source.singleMode==single);
        assert(sk_scroll_copy(buffer,data,w,h));
        sk_scroll_release(buffer);
        for(size_t i=0;i<(size_t)w*h*4;i+=4) {
            assert(abs(data[i]-51)<16 && abs(data[i+1]-128)<16 && abs(data[i+2]-204)<16);
        }
        fprintf(stderr,"显示器选区过滤通过：%s。\n",single?"兼容采集":"视频流");
    }
    free(data);
    sk_close(raw);
    [fixture close];
}

int main(int argc,const char *argv[]){ @autoreleasepool {
    BOOL display=argc==2 && strcmp(argv[1],"--display")==0;
    if (argc!=1 && !display) return 2;
    if(@available(macOS 14.4,*)) {
        if (display && !CGPreflightScreenCaptureAccess()) {
            fprintf(stderr,"跳过显示器测试：当前进程未获授权，不申请权限。\n");
            return 77;
        }
        sk_release(sk_layer());
        if (display) {
            for (NSScreen *target in NSScreen.screens) testDisplay(target);
            return 0;
        }
        testMaskPixels();
        NSScreen *screen=NSScreen.mainScreen;
        void *layer=NULL;
        void *raw=sk_create(1,0,[screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue],&layer);
        NSPanel *overlay=(__bridge NSPanel *)raw;
        NSRect area=NSMakeRect(NSMinX(screen.frame)+80,NSMinY(screen.frame)+180,320,240);
        NSPanel *fixture=[[NSPanel alloc] initWithContentRect:area styleMask:NSWindowStyleMaskBorderless backing:NSBackingStoreBuffered defer:NO];
        fixture.releasedWhenClosed=NO;fixture.hasShadow=NO;
        fixture.backgroundColor=[NSColor colorWithSRGBRed:0.2 green:0.5 blue:0.8 alpha:1];
        [fixture orderFrontRegardless];
        [fixture displayIfNeeded];
        SnapKitScrollPanel *panel=makeScrollPanel((id)overlay.contentView,screen,area,NO,NO);
        NSArray<NSPanel *> *masks=panel.masks;
        checkMasks(panel,screen,area);
        fprintf(stderr,"已校验 %lu 个独立显示区域的遮罩位置及挖空范围。\n",(unsigned long)masks.count);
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
        __block NSUInteger excluded=0;
        [SCShareableContent getCurrentProcessShareableContentWithCompletionHandler:^(SCShareableContent *content,NSError *error){
            dispatch_async(dispatch_get_main_queue(),^{
                for(SCWindow *w in content.windows) {
                    if(w.windowID==fixture.windowNumber)only=w;
                    if(w.windowID==panel.windowNumber || w.windowID==masks.firstObject.windowNumber) excluded++;
                }
            });
        }];
        CFTimeInterval until=CACurrentMediaTime()+3;
        while(!only && CACurrentMediaTime()<until)sk_drain();
        assert(only && excluded==2);
        SCContentFilter *filter=[[SCContentFilter alloc] initWithDesktopIndependentWindow:only];
        testStreamCallback(panel,raw,filter);
        testSource(panel,raw,filter,NO,fixture);
        testSource(panel,raw,filter,YES,fixture);
        SnapKitRegionStream *blocked=[SnapKitRegionStream new];panel.source=blocked;
        blocked.filter=filter;blocked.configuration=[SCStreamConfiguration new];
        [blocked startFailed:SKStart error:[NSError errorWithDomain:SCStreamErrorDomain code:SCStreamErrorUserDeclined userInfo:nil]];
        assert(!blocked.singleMode && blocked.stopped && blocked.errorCode==-3801);
        sk_scroll_status(raw,"检查屏幕录制权限",240,NO,NO,NO,NO,NULL,0,0);
        assert(!panel.resumeButton.hidden && panel.resumeButton.image && !panel.resumeButton.toolTip);
        assert(NSContainsRect(panel.badge.bounds,panel.resumeButton.frame));
        assert(panel.finishButton.enabled && panel.editButton.enabled);
        assert(masks.firstObject.visible);
        sk_end_tools(raw);
        assert(!panel.visible && !panel.masks);
        for(NSPanel *mask in masks) assert(!mask.visible);
        panel=makeScrollPanel((id)overlay.contentView,screen,area,YES,YES);
        assert([panel.editButton.toolTip isEqualToString:@"Annotate"]);
        assert([panel.finishButton.toolTip hasPrefix:@"Finish"]);
        masks=panel.masks;
        [fixture close];sk_close(raw);
        for(NSPanel *mask in masks) assert(!mask.visible);
        puts("遮罩像素、鼠标穿透配置、浮层识别与回收、自动取帧及故障降级检查通过");
    } else {return 77;}
    return 0;
}}
