#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <CoreVideo/CoreVideo.h>
#import <CoreMedia/CoreMedia.h>

// 流和兼容取帧共用同一个选区过滤器，绝不能在未排除浮层时启动。
enum { SKNoSource=-1, SKList=-2, SKDisplay=-3, SKOverlay=-4, SKOutput=-5,
       SKStart=-6, SKInterrupted=-7, SKSingle=-8, SKFirstFrame=-9, SKRead=-10 };

API_AVAILABLE(macos(12.3))
@interface SnapKitRegionStream : NSObject <SCStreamOutput,SCStreamDelegate>
@property (strong) SCStream *stream;
@property (strong) SCContentFilter *filter;
@property (strong) SCStreamConfiguration *configuration;
@property (atomic) BOOL stopped;
@property (atomic) BOOL ready;
@property (atomic) BOOL paused;
@property (nonatomic) int failure;
@property (nonatomic) NSInteger errorCode;
@property (nonatomic) BOOL singleMode;
@property (nonatomic) BOOL pending;
@property (nonatomic) CFTimeInterval started;
@property (nonatomic) CFTimeInterval sampleTime;
@property (nonatomic) CFTimeInterval wheelUntil;
@property (nonatomic) CVPixelBufferRef latest;
@property (nonatomic) CFTimeInterval updated;
@property (nonatomic) CFTimeInterval pendingSince;
@end

@implementation SnapKitRegionStream
- (void)acceptFrame:(CVPixelBufferRef)frame {
    if (!frame || CVPixelBufferGetPixelFormatType(frame)!=kCVPixelFormatType_32BGRA) return;
    @synchronized(self) {
        if (self.stopped || self.paused) return;
        self.updated=CACurrentMediaTime();
        if (_latest) CVPixelBufferRelease(_latest);
        else self.pendingSince=self.updated;
        _latest=CVPixelBufferRetain(frame);
        self.ready=YES;
    }
}
- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sample ofType:(SCStreamOutputType)type {
    if (type!=SCStreamOutputTypeScreen || !CMSampleBufferIsValid(sample)) return;
    NSArray *attachments=(__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(sample,false);
    NSNumber *status=[attachments.firstObject objectForKey:SCStreamFrameInfoStatus];
    if (!status || (status.integerValue!=SCFrameStatusComplete && status.integerValue!=SCFrameStatusStarted)) return;
    @synchronized(self) {
        if(stream==_stream) [self acceptFrame:CMSampleBufferGetImageBuffer(sample)];
    }
}
- (void)detach {
    SCStream *stream;
    @synchronized(self) {
        stream=_stream;
        _stream=nil;
        if(_latest) {CVPixelBufferRelease(_latest);_latest=NULL;}
    }
    [stream stopCaptureWithCompletionHandler:nil];
}
- (void)stop {
    self.stopped=YES;
    [self detach];
    self.filter=nil;
    self.configuration=nil;
}
- (void)dealloc { if(_latest) CVPixelBufferRelease(_latest); }
- (void)fail:(int)stage error:(NSError *)error {
    if (self.stopped || self.failure) return;
    self.errorCode=error.code;
    self.failure=stage;
    [self stop];
}
- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
    dispatch_async(dispatch_get_main_queue(),^{
        if(self.stream==stream) [self fail:SKInterrupted error:error];
    });
}
- (void)startFailed:(int)stage error:(NSError *)error {
    if (self.stopped || self.failure || self.singleMode) return;
    // 只对启动时的技术故障降级；拒绝授权、用户停录和已在运行的流不自动重开。
    if (@available(macOS 14.0,*)) {
        BOOL transient=!error || ([error.domain isEqualToString:SCStreamErrorDomain] &&
            (error.code==SCStreamErrorFailedToStart || error.code==SCStreamErrorInternalError ||
             error.code==SCStreamErrorInvalidParameter || error.code==SCStreamErrorFailedApplicationConnectionInterrupted));
        if (transient && !self.ready && self.filter && self.configuration) {
            [self detach];
            self.singleMode=YES;
            return;
        }
    }
    [self fail:stage error:error];
}
- (void)pollAt:(CFTimeInterval)now wheel:(BOOL)wheel flush:(BOOL)flush {
    if(self.stopped || self.paused || self.failure) return;
    if (!self.singleMode && self.stream && !self.ready && now-self.started>3.5) {
        [self startFailed:SKFirstFrame error:nil];
    }
    if (!self.singleMode) return;
    if (@available(macOS 14.0,*)) {
        if (wheel) self.wheelUntil=now+0.55;
        if (self.pending) {
            if (now-self.sampleTime>3.5) [self fail:SKSingle error:nil];
            return;
        }
        // 兼容路径只保留一个请求；滚动结束后也补取稳定的一帧。
        if (self.ready && !flush && now>self.wheelUntil && now-self.sampleTime<0.65) return;
        if (self.ready && flush && (self.latest || now-self.sampleTime<0.12)) return;
        self.pending=YES;
        self.sampleTime=now;
        __weak SnapKitRegionStream *weak=self;
        [SCScreenshotManager captureSampleBufferWithFilter:self.filter configuration:self.configuration completionHandler:^(CMSampleBufferRef sample,NSError *error){
            CVPixelBufferRef pixel=sample && CMSampleBufferIsValid(sample)?CMSampleBufferGetImageBuffer(sample):NULL;
            if (pixel) CVPixelBufferRetain(pixel);
            dispatch_async(dispatch_get_main_queue(),^{
                SnapKitRegionStream *owner=weak;
                if(owner && !owner.stopped) {
                    owner.pending=NO;
                    if(error || !pixel || CVPixelBufferGetPixelFormatType(pixel)!=kCVPixelFormatType_32BGRA) [owner fail:SKSingle error:error];
                    else [owner acceptFrame:pixel];
                }
                if(pixel) CVPixelBufferRelease(pixel);
            });
        }];
    }
}
- (void)startFilter:(SCContentFilter *)filter rect:(NSRect)source pixels:(NSSize)size {
    SCStreamConfiguration *config=[SCStreamConfiguration new];
    config.sourceRect=source;
    config.width=(size_t)size.width;
    config.height=(size_t)size.height;
    config.pixelFormat=kCVPixelFormatType_32BGRA;
    config.showsCursor=NO;
    config.minimumFrameInterval=CMTimeMake(1,15);
    config.queueDepth=3;
    config.colorSpaceName=kCGColorSpaceSRGB;
    self.filter=filter;
    self.configuration=config;
    SCStream *stream=[[SCStream alloc] initWithFilter:filter configuration:config delegate:self];
    NSError *error=nil;
    dispatch_queue_t queue=dispatch_queue_create("snapkit.scroll.frames",DISPATCH_QUEUE_SERIAL);
    if (![stream addStreamOutput:self type:SCStreamOutputTypeScreen sampleHandlerQueue:queue error:&error]) {
        [self startFailed:SKOutput error:error];
        return;
    }
    self.started=CACurrentMediaTime();
    @synchronized(self){_stream=stream;}
    __weak SnapKitRegionStream *weak=self;
    [stream startCaptureWithCompletionHandler:^(NSError *startError){
        if(!startError)return;
        dispatch_async(dispatch_get_main_queue(),^{
            SnapKitRegionStream *owner=weak;
            if(owner.stream==stream) [owner startFailed:SKStart error:startError];
        });
    }];
}
- (void)startOn:(uint32_t)display rect:(NSRect)source pixels:(NSSize)size excluded:(NSSet<NSNumber *> *)ids attempt:(NSUInteger)attempt {
    if(self.stopped)return;
    __weak SnapKitRegionStream *weak=self;
    // 首轮只查可见窗口。WindowServer 可能晚于 orderFront 发布浮层，重查时包含未上屏窗口。
    [SCShareableContent getShareableContentExcludingDesktopWindows:YES onScreenWindowsOnly:attempt==0 completionHandler:^(SCShareableContent *content,NSError *error){
        dispatch_async(dispatch_get_main_queue(),^{
            SnapKitRegionStream *owner=weak;
            if (!owner || owner.stopped) return;
            if (error) { [owner fail:SKList error:error];return; }
            SCDisplay *target=nil;
            for(SCDisplay *candidate in content.displays) if(candidate.displayID==display) target=candidate;
            NSMutableArray<SCWindow *> *exclude=[NSMutableArray array];
            for(SCWindow *window in content.windows) if([ids containsObject:@(window.windowID)]) [exclude addObject:window];
            if (!target || exclude.count!=ids.count || ids.count!=2) {
                if (attempt<3) {
                    dispatch_after(dispatch_time(DISPATCH_TIME_NOW,(100LL<<attempt)*NSEC_PER_MSEC),dispatch_get_main_queue(),^{
                        [weak startOn:display rect:source pixels:size excluded:ids attempt:attempt+1];
                    });
                    return;
                }
                [owner fail:target?SKOverlay:SKDisplay error:nil];return;
            }
            SCContentFilter *filter=[[SCContentFilter alloc] initWithDisplay:target excludingWindows:exclude];
            [owner startFilter:filter rect:source pixels:size];
        });
    }];
}
@end

// 与主工具栏一致：42 × 44 的点击区，组间留 10，左右各留 6。
static const CGFloat SKButtonWidth=42, SKBarHeight=44, SKBarPad=6, SKGroupGap=10;
static const CGFloat SKPreviewInset=2, SKPanelGap=6, SKBadgeHeight=24;

static NSColor *scrollColor(int r,int g,int b) {
    return [NSColor colorWithSRGBRed:r/255.0 green:g/255.0 blue:b/255.0 alpha:1];
}

// 使用实时桌面作为底图，不能重新显示普通截图时冻结的编辑窗口。
@interface SnapKitScrollMaskView : NSView
@property NSRect selection;
@end
@implementation SnapKitScrollMaskView
- (void)drawRect:(NSRect)dirty {
    CGContextRef ctx=NSGraphicsContext.currentContext.CGContext;
    CGContextClearRect(ctx,dirty);
    CGContextAddRect(ctx,self.bounds);
    if (!NSIsEmptyRect(_selection)) CGContextAddRect(ctx,_selection);
    // 与 src/render.rs 的普通框选遮罩保持相同的黑色透明度。
    CGContextSetRGBFillColor(ctx,0,0,0,116.0/255.0);
    CGContextEOFillPath(ctx);
    if (NSIsEmptyRect(_selection)) return;

    // 描边放在选区外，贴屏幕边缘时才向内收，避免整屏框选时看不到边界。
    NSRect outer=NSIntersectionRect(self.bounds,NSInsetRect(_selection,-2,-2));
    [scrollColor(0,190,124) setStroke];
    CGContextStrokeRectWithWidth(ctx,NSInsetRect(outer,1,1),2);
}
@end

static NSPanel *scrollMask(NSRect frame,NSRect region) {
    NSPanel *mask=[[NSPanel alloc] initWithContentRect:frame
        styleMask:NSWindowStyleMaskBorderless|NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    mask.releasedWhenClosed=NO;
    mask.opaque=NO;mask.backgroundColor=NSColor.clearColor;mask.hasShadow=NO;
    mask.ignoresMouseEvents=YES;
    configureCapturePanel(mask);
    mask.level=NSPopUpMenuWindowLevel-1;
    mask.animationBehavior=NSWindowAnimationBehaviorNone;
    SnapKitScrollMaskView *view=[[SnapKitScrollMaskView alloc] initWithFrame:NSMakeRect(0,0,NSWidth(frame),NSHeight(frame))];
    // region 已经是 AppKit 全局点坐标。保留 Retina 的半点边界，只平移原点。
    if (!NSIsEmptyRect(region)) view.selection=NSOffsetRect(region,-NSMinX(frame),-NSMinY(frame));
    mask.contentView=view;
    return mask;
}

@interface SnapKitScrollPanel : NSPanel
@property uint64_t serial;
@property size_t slot;
@property (copy) NSArray<NSPanel *> *masks;
@property BOOL english;
@property BOOL tooltips;
@property BOOL canUndo;
@property (strong) NSView *badge;
@property (strong) NSView *actionStrip;
@property (strong) NSView *preview;
@property (strong) NSView *indicator;
@property (strong) NSTextField *heightLabel;
@property (strong) NSImageView *thumbnail;
@property (strong) NSButton *finishButton;
@property (strong) NSButton *editButton;
@property (strong) NSButton *resumeButton;
@property (strong) id source;
@property uint32_t displayID;
@property NSRect crop;
@property NSSize pixels;
@property (strong) id localWheel;
@property (strong) id globalWheel;
@property NSUInteger wheelEvents;
@end
@implementation SnapKitScrollPanel
- (BOOL)canBecomeKeyWindow { return YES; }
- (void)fitPreview:(NSSize)image {
    if (image.width<=0 || image.height<=0) return;
    NSRect bounds=(self.screen ?: NSScreen.mainScreen).visibleFrame;
    CGFloat w=NSWidth(self.frame);
    CGFloat chrome=SKBarHeight+SKBadgeHeight+2*SKPanelGap+2*SKPreviewInset;
    CGFloat maxH=MAX(1,MIN(450,NSHeight(bounds)-chrome-16));
    CGFloat factor=MIN((w-2*SKPreviewInset)/image.width,maxH/image.height);
    NSSize size=NSMakeSize(MAX(1,round(image.width*factor)),MAX(1,round(image.height*factor)));
    NSRect frame=self.frame;
    frame.size.height=chrome+size.height;
    // 以操作条为锚，滚动过程中不让按钮跟着图片高度上下跳动。
    frame.origin.y=MAX(NSMinY(bounds)+8,MIN(frame.origin.y,NSMaxY(bounds)-8-frame.size.height));
    NSRect preview=NSMakeRect(floor((w-size.width)/2)-SKPreviewInset,SKBarHeight+SKPanelGap,
                             size.width+2*SKPreviewInset,size.height+2*SKPreviewInset);
    CGFloat badgeW=self.resumeButton.hidden ? 88 : 112;
    NSRect badge=NSMakeRect((w-badgeW)/2,NSHeight(frame)-SKBadgeHeight,badgeW,SKBadgeHeight);
    if(NSEqualRects(frame,self.frame) && NSEqualRects(preview,self.preview.frame) && NSEqualRects(badge,self.badge.frame)) return;
    if(!NSEqualRects(frame,self.frame)) [self setFrame:frame display:NO];
    self.preview.frame=preview;
    self.thumbnail.frame=NSInsetRect(self.preview.bounds,SKPreviewInset,SKPreviewInset);
    self.badge.frame=badge;
    [self invalidateShadow];
}
- (void)sendActionCode:(int)kind {
    __weak SnapKitScrollPanel *weak=self;
    dispatch_async(dispatch_get_main_queue(),^{
        SnapKitScrollPanel *panel=weak;
        if(panel.visible) sk_input(panel.serial,panel.slot,kind,0,0,NULL);
    });
}
- (void)clicked:(NSButton *)sender { [self sendActionCode:(int)sender.tag]; }
- (void)cancelOperation:(id)sender { [self sendActionCode:Back]; }
- (BOOL)performKeyEquivalent:(NSEvent *)event {
    if ((event.modifierFlags & NSEventModifierFlagCommand) && [event.charactersIgnoringModifiers.lowercaseString isEqualToString:@"z"]) {
        if (self.canUndo && !event.isARepeat) [self sendActionCode:ScrollUndo];
        return YES;
    }
    return [super performKeyEquivalent:event];
}
- (void)keyDown:(NSEvent *)event {
    if(event.keyCode==53) [self sendActionCode:Back];
    else if((event.keyCode==36 || event.keyCode==76) && self.finishButton.enabled) [self sendActionCode:ScrollDone];
    else [super keyDown:event];
}
- (void)close {
    if(self.localWheel) [NSEvent removeMonitor:self.localWheel];
    if(self.globalWheel) [NSEvent removeMonitor:self.globalWheel];
    self.localWheel=nil; self.globalWheel=nil;
    if(@available(macOS 12.3,*)) [(SnapKitRegionStream *)self.source stop];
    self.source=nil;
    for (NSPanel *mask in self.masks) [mask close];
    self.masks=nil;
    [super close];
}
- (void)trackScroll:(NSRect)rect {
    // 只统计选区内的纵向滚轮事件，不截获按键，不模拟滚动。
    __weak SnapKitScrollPanel *weak=self;
    void (^wheel)(NSEvent *)=^(NSEvent *event){
        if(event.scrollingDeltaY!=0 && NSPointInRect(NSEvent.mouseLocation,rect)) weak.wheelEvents++;
    };
    self.globalWheel=[NSEvent addGlobalMonitorForEventsMatchingMask:NSEventMaskScrollWheel handler:wheel];
    self.localWheel=[NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskScrollWheel handler:^NSEvent *(NSEvent *e){wheel(e);return e;}];
}
@end

static SnapKitScrollPanel *scrollPanel(void *ptr) {
    SnapKitMetalView *view=(SnapKitMetalView *)[(__bridge NSPanel *)ptr contentView];
    return [view.accessory isKindOfClass:SnapKitScrollPanel.class]?(SnapKitScrollPanel *)view.accessory:nil;
}
static void scrollLabel(SnapKitScrollPanel *panel, NSView *view, NSString *zh, NSString *en) {
    NSString *label=panel.english ? en : zh;
    [view setAccessibilityLabel:label];
    view.toolTip=panel.tooltips ? label : nil;
}
// 使用主视图 icons.rs 的中心坐标与笔宽；系统符号在不同版本上形状和字重会变化。
static NSImage *scrollIcon(int code) {
    return [NSImage imageWithSize:NSMakeSize(22,22) flipped:YES drawingHandler:^BOOL(NSRect rect){
        NSBezierPath *p=[NSBezierPath bezierPath];
        p.lineWidth=code==ScrollDone ? 1.9 : 1.5;
        p.lineJoinStyle=NSLineJoinStyleRound;
        p.lineCapStyle=NSLineCapStyleRound;
        NSPoint (^at)(CGFloat,CGFloat)=^NSPoint(CGFloat x,CGFloat y){return NSMakePoint(NSMidX(rect)+x,NSMidY(rect)+y);};
        switch(code) {
            case ScrollEdit:
                [scrollColor(67,71,75) setStroke];
                [p moveToPoint:at(-8,8)];[p lineToPoint:at(-7,3.5)];[p lineToPoint:at(4.5,-8)];
                [p lineToPoint:at(8,-4.5)];[p lineToPoint:at(-3.5,7)];[p closePath];
                [p moveToPoint:at(2,-5.5)];[p lineToPoint:at(5.5,-2)];break;
            case Back:
                [scrollColor(248,82,82) setStroke];
                [p moveToPoint:at(-6.5,-6.5)];[p lineToPoint:at(6.5,6.5)];
                [p moveToPoint:at(-6.5,6.5)];[p lineToPoint:at(6.5,-6.5)];break;
            case ScrollDone:
                [scrollColor(0,190,124) setStroke];
                [p moveToPoint:at(-8,0)];[p lineToPoint:at(-2,6)];[p lineToPoint:at(8,-6)];break;
            case ScrollResume:
                [NSColor.whiteColor setStroke];
                [p moveToPoint:at(-3,-5)];[p lineToPoint:at(5,0)];[p lineToPoint:at(-3,5)];[p closePath];break;
            default:
                [NSColor.whiteColor setStroke];
                [p appendBezierPathWithArcWithCenter:at(0,0) radius:5.5 startAngle:0 endAngle:310];
                [p lineToPoint:at(3.5,-8)];[p moveToPoint:at(3.5,-4.2)];[p lineToPoint:at(-0.5,-4.2)];break;
        }
        [p stroke];return YES;
    }];
}

@interface SnapKitScrollButton : NSButton
@property (strong) NSTrackingArea *hoverArea;
@property BOOL hovered;
@end
@implementation SnapKitScrollButton
- (void)updateTrackingAreas {
    [super updateTrackingAreas];
    if (self.hoverArea) [self removeTrackingArea:self.hoverArea];
    self.hoverArea=[[NSTrackingArea alloc] initWithRect:NSZeroRect options:NSTrackingMouseEnteredAndExited|NSTrackingActiveAlways|NSTrackingInVisibleRect owner:self userInfo:nil];
    [self addTrackingArea:self.hoverArea];
}
- (void)mouseEntered:(NSEvent *)event {self.hovered=YES;self.needsDisplay=YES;}
- (void)mouseExited:(NSEvent *)event {self.hovered=NO;self.needsDisplay=YES;}
- (void)drawRect:(NSRect)dirty {
    if(self.enabled && (self.hovered || self.highlighted)) {
        NSColor *fill=self.tag==ScrollResume ? [NSColor colorWithWhite:1 alpha:0.2] : scrollColor(237,240,242);
        [fill setFill];
        CGFloat inset=self.tag==ScrollResume?2:4;
        [[NSBezierPath bezierPathWithRoundedRect:NSInsetRect(self.bounds,inset,inset) xRadius:6 yRadius:6] fill];
    }
    NSRect box=NSMakeRect(NSMidX(self.bounds)-11,NSMidY(self.bounds)-11,22,22);
    [self.image drawInRect:box fromRect:NSZeroRect operation:NSCompositingOperationSourceOver fraction:self.enabled?1:0.38 respectFlipped:YES hints:nil];
}
@end

static NSButton *scrollButton(SnapKitScrollPanel *panel, int code, NSRect frame, NSString *zh, NSString *en){
    SnapKitScrollButton *button=[[SnapKitScrollButton alloc] initWithFrame:frame];
    button.title=@"";button.target=panel;button.action=@selector(clicked:);
    button.tag=code;
    button.bordered=NO;
    button.imagePosition=NSImageOnly;
    button.image=scrollIcon(code);
    scrollLabel(panel,button,zh,en);
    [(code==ScrollResume ? panel.badge : panel.actionStrip) addSubview:button];
    return button;
}
static SnapKitScrollPanel *makeScrollPanel(SnapKitMetalView *view,NSScreen *screen,NSRect region,BOOL tooltips,BOOL english){
    NSRect bounds=screen.visibleFrame;
    CGFloat w=3*SKButtonWidth+2*SKBarPad+SKGroupGap;
    CGFloat h=MIN(450+SKBarHeight+SKBadgeHeight+2*SKPanelGap+2*SKPreviewInset,NSHeight(bounds)-16);
    CGFloat x=NSMaxX(region)+14;
    if(x+w>NSMaxX(bounds)-8) x=NSMinX(region)-w-14;
    if(x<NSMinX(bounds)+8) x=NSMaxX(bounds)-w-12;
    CGFloat y=MAX(NSMinY(bounds)+8,MIN(NSMaxY(region),NSMaxY(bounds)-8)-h);
    SnapKitScrollPanel *panel=[[SnapKitScrollPanel alloc] initWithContentRect:NSMakeRect(x,y,w,h) styleMask:NSWindowStyleMaskBorderless|NSWindowStyleMaskNonactivatingPanel backing:NSBackingStoreBuffered defer:NO];
    panel.level=NSPopUpMenuWindowLevel;
    configureCapturePanel(panel);
    panel.releasedWhenClosed=NO;
    panel.opaque=NO; panel.backgroundColor=NSColor.clearColor; panel.hasShadow=YES;
    panel.movableByWindowBackground=YES;
    panel.serial=view.serial; panel.slot=view.slot;
    panel.english=english;
    panel.tooltips=tooltips;
    NSView *root=panel.contentView;
    root.wantsLayer=YES;
    panel.badge=[[NSView alloc] initWithFrame:NSZeroRect];
    panel.badge.wantsLayer=YES;panel.badge.layer.cornerRadius=6;
    panel.badge.layer.backgroundColor=[NSColor colorWithWhite:0.1 alpha:0.87].CGColor;
    [root addSubview:panel.badge];
    panel.indicator=[[NSView alloc] initWithFrame:NSMakeRect(9,8.5,7,7)];
    panel.indicator.wantsLayer=YES;
    panel.indicator.layer.cornerRadius=3.5;
    [panel.badge addSubview:panel.indicator];
    panel.heightLabel=[NSTextField labelWithString:@""];
    panel.heightLabel.frame=NSMakeRect(18,4,66,16);panel.heightLabel.alignment=NSTextAlignmentCenter;
    panel.heightLabel.font=[NSFont monospacedDigitSystemFontOfSize:12 weight:NSFontWeightMedium];
    panel.heightLabel.textColor=NSColor.whiteColor;
    [panel.badge addSubview:panel.heightLabel];
    panel.preview=[[NSView alloc] initWithFrame:NSZeroRect];
    panel.preview.wantsLayer=YES;panel.preview.layer.masksToBounds=YES;
    panel.preview.layer.cornerRadius=6;panel.preview.layer.backgroundColor=scrollColor(252,252,252).CGColor;
    [root addSubview:panel.preview];
    panel.thumbnail=[[NSImageView alloc] initWithFrame:NSZeroRect];
    panel.thumbnail.imageScaling=NSImageScaleProportionallyUpOrDown;
    [panel.preview addSubview:panel.thumbnail];
    panel.actionStrip=[[NSView alloc] initWithFrame:NSMakeRect(0,0,w,SKBarHeight)];
    panel.actionStrip.wantsLayer=YES;panel.actionStrip.layer.cornerRadius=8;
    panel.actionStrip.layer.backgroundColor=scrollColor(252,252,252).CGColor;
    [root addSubview:panel.actionStrip];
    CGFloat group=SKBarPad+SKButtonWidth+SKGroupGap;
    NSView *rule=[[NSView alloc] initWithFrame:NSMakeRect(group-SKGroupGap/2,8,1,SKBarHeight-16)];
    rule.wantsLayer=YES;rule.layer.backgroundColor=scrollColor(223,225,227).CGColor;
    [panel.actionStrip addSubview:rule];
    panel.editButton=scrollButton(panel,ScrollEdit,NSMakeRect(SKBarPad,0,SKButtonWidth,SKBarHeight),@"标注长图",@"Annotate");
    scrollButton(panel,Back,NSMakeRect(group,0,SKButtonWidth,SKBarHeight),@"返回选区  Esc",@"Back to selection  Esc");
    panel.finishButton=scrollButton(panel,ScrollDone,NSMakeRect(group+SKButtonWidth,0,SKButtonWidth,SKBarHeight),@"完成  Enter",@"Finish  Enter");
    panel.resumeButton=scrollButton(panel,ScrollResume,NSMakeRect(84,0,24,24),@"继续",@"Resume");
    panel.resumeButton.hidden=YES;
    [panel fitPreview:region.size];
    // 第一扇窗口只负责选区所在屏幕。其他屏幕全暗，镜像显示器不重复覆盖。
    NSMutableArray<NSPanel *> *masks=[NSMutableArray arrayWithObject:scrollMask(screen.frame,region)];
    for (NSScreen *other in NSScreen.screens) {
        if (!NSIntersectsRect(other.frame,screen.frame)) [masks addObject:scrollMask(other.frame,NSZeroRect)];
    }
    panel.masks=masks; view.accessory=panel;
    for (NSPanel *mask in masks) [mask orderFrontRegardless];
    [panel orderFrontRegardless];
    [panel makeKeyWindow];
    return panel;
}
bool sk_scroll_available(void) {
    if (@available(macOS 12.3,*)) return YES;
    return NO;
}
void sk_scroll_retry(void *ptr) {
    if (@available(macOS 12.3,*)) {
        SnapKitScrollPanel *panel=scrollPanel(ptr);
        if(!panel)return;
        [(SnapKitRegionStream *)panel.source stop];
        panel.wheelEvents=0;
        SnapKitRegionStream *source=[SnapKitRegionStream new];panel.source=source;
        // 只采集目标显示器，遮罩和绿色边框共用一个被排除的窗口。
        NSSet *ids=[NSSet setWithObjects:@(panel.windowNumber),@(panel.masks.firstObject.windowNumber),nil];
        [source startOn:panel.displayID rect:panel.crop pixels:panel.pixels excluded:ids attempt:0];
    }
}
bool sk_scroll_begin(void *ptr,uint32_t display,uint32_t x,uint32_t y,uint32_t width,uint32_t height,bool tooltips,bool english) {
    if (@available(macOS 12.3,*)) {
        SnapKitMetalView *view=(SnapKitMetalView *)[(__bridge NSPanel *)ptr contentView];
        NSScreen *screen=screenFor(display);
        if (!screen) return NO;
        CGFloat scale=screen.backingScaleFactor;
        NSRect crop=NSMakeRect(x/scale,y/scale,width/scale,height/scale);
        NSRect region=NSMakeRect(NSMinX(screen.frame)+crop.origin.x,NSMaxY(screen.frame)-NSMaxY(crop),crop.size.width,crop.size.height);
        SnapKitScrollPanel *panel=makeScrollPanel(view,screen,region,tooltips,english);
        [panel trackScroll:region];
        panel.displayID=display;panel.crop=crop;panel.pixels=NSMakeSize(width,height);
        sk_scroll_retry(ptr);
        return YES;
    }
    return NO;
}
// 每次只借出一帧；定时器取走后由工作线程转换并释放。停止时不会跨会话复用最新帧。
void *sk_scroll_take(void *ptr,uint32_t *wheel,int *state,bool flush) {
    SnapKitScrollPanel *panel=scrollPanel(ptr);
    *wheel=(uint32_t)panel.wheelEvents;panel.wheelEvents=0;
    *state=-1;
    if (@available(macOS 12.3,*)) {
        SnapKitRegionStream *source=panel.source;
        if(!source) return NULL;
        [source pollAt:CACurrentMediaTime() wheel:*wheel>0 flush:flush];
        if(source.failure){*state=source.failure;return NULL;}
        @synchronized(source){
            *state=source.ready?1:0;
            if(source.pending && flush && !source.latest){*state=2;return NULL;}
            if(!source.latest || source.paused) return NULL;
            CFTimeInterval now=CACurrentMediaTime();
            // 连续滚动最多等一个轮询周期，以免快速滚动错过重叠区域。
            if(!flush && now-source.updated<0.045 && now-source.pendingSince<0.085){*state=2;return NULL;}
            CVPixelBufferRef buffer=source.latest;source.latest=NULL;
            return buffer;
        }
    }
    return NULL;
}
bool sk_scroll_copy(void *owned,uint8_t *dst,uint32_t w,uint32_t h) {
    CVPixelBufferRef buffer=(CVPixelBufferRef)owned;
    if(CVPixelBufferGetWidth(buffer)!=w || CVPixelBufferGetHeight(buffer)!=h || CVPixelBufferGetBytesPerRow(buffer)<4*w) return NO;
    if(CVPixelBufferLockBaseAddress(buffer,kCVPixelBufferLock_ReadOnly)!=kCVReturnSuccess) return NO;
    const uint8_t *base=CVPixelBufferGetBaseAddress(buffer);
    if(base){
        size_t stride=CVPixelBufferGetBytesPerRow(buffer);
        for(uint32_t y=0;y<h;y++){
            const uint8_t *src=base+y*stride;
            for(uint32_t x=0;x<w;x++,src+=4,dst+=4){dst[0]=src[2];dst[1]=src[1];dst[2]=src[0];dst[3]=255;}
        }
    }
    CVPixelBufferUnlockBaseAddress(buffer,kCVPixelBufferLock_ReadOnly);
    return base!=NULL;
}
void sk_scroll_release(void *owned){CVPixelBufferRelease((CVPixelBufferRef)owned);}
int sk_scroll_failed(void *ptr,int stage) {
    if (@available(macOS 12.3,*)) {
        SnapKitRegionStream *source=scrollPanel(ptr).source;
        if(!source.failure) [source fail:stage error:nil];
        return (int)source.errorCode;
    }
    return 0;
}
void sk_scroll_status(void *ptr,const char *message,uint32_t height,bool undo,bool paused,bool busy,bool uncertain,const uint8_t *rgba,uint32_t w,uint32_t h){
    SnapKitScrollPanel *panel=scrollPanel(ptr);
    panel.heightLabel.stringValue=[NSString stringWithFormat:@"%u px",height];
    panel.canUndo=undo && !busy;
    BOOL ready=YES,failed=NO;
    if (@available(macOS 12.3,*)) {
        SnapKitRegionStream *source=panel.source;
        failed=source.failure!=0;
        ready=source.ready||failed;
    }
    panel.finishButton.enabled=ready && !busy;
    panel.editButton.enabled=ready && !busy;
    NSColor *color=failed ? NSColor.systemRedColor : (!ready || busy) ? NSColor.systemGrayColor : (paused || uncertain) ? NSColor.systemOrangeColor : NSColor.systemGreenColor;
    panel.indicator.layer.backgroundColor=color.CGColor;
    if(failed) {
        NSString *error=[NSString stringWithUTF8String:message];
        scrollLabel(panel,panel.indicator,error,error);
    } else if(uncertain) {
        scrollLabel(panel,panel.indicator,@"请回滚一点，再慢慢滚动",@"Scroll back slightly and slow down");
    } else {
        scrollLabel(panel,panel.indicator,@"上下滚动截图",@"Scroll up or down");
    }
    if(paused || failed) panel.resumeButton.image=scrollIcon(failed?-1:ScrollResume);
    scrollLabel(panel,panel.resumeButton,failed?@"重试":@"继续",failed?@"Retry":@"Resume");
    panel.resumeButton.hidden=!paused && !failed;
    // 首帧之前也可能出现重试按钮，此时按初始预览范围重新排布高度标签。
    NSSize imageSize=panel.thumbnail.image ? panel.thumbnail.image.size : panel.thumbnail.bounds.size;
    [panel fitPreview:(w && h) ? NSMakeSize(w,h) : imageSize];
    if(@available(macOS 12.3,*)) {
        SnapKitRegionStream *source=panel.source;
        @synchronized(source){
            source.paused=paused;
            if (paused && source.latest) {CVPixelBufferRelease(source.latest);source.latest=NULL;}
        }
    }
    if(!rgba || !w || !h) return;
    NSBitmapImageRep *rep=[[NSBitmapImageRep alloc] initWithBitmapDataPlanes:NULL pixelsWide:w pixelsHigh:h bitsPerSample:8 samplesPerPixel:4 hasAlpha:YES isPlanar:NO colorSpaceName:NSDeviceRGBColorSpace bitmapFormat:NSBitmapFormatAlphaNonpremultiplied bytesPerRow:w*4 bitsPerPixel:32];
    if(!rep.bitmapData)return;
    memcpy(rep.bitmapData,rgba,(size_t)w*h*4);
    NSImage *img=[[NSImage alloc] initWithSize:NSMakeSize(w,h)];[img addRepresentation:rep];panel.thumbnail.image=img;
}
