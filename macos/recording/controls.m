#import "controls.h"
#import "style.h"
#import <QuartzCore/QuartzCore.h>

// 让原生按钮负责命中、键盘与辅助功能；只绘制在深色背景上可辨识的图标和按下态。
@interface SKRecordButton : NSButton
@property(strong) NSTrackingArea *hoverArea;
@property BOOL hovered, confirm, primary;
@end
@implementation SKRecordButton
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }
- (void)updateTrackingAreas {
    [super updateTrackingAreas];
    if (_hoverArea) [self removeTrackingArea:_hoverArea];
    _hoverArea=[[NSTrackingArea alloc] initWithRect:NSZeroRect
        options:NSTrackingMouseEnteredAndExited|NSTrackingActiveAlways|NSTrackingInVisibleRect
        owner:self userInfo:nil];
    [self addTrackingArea:_hoverArea];
}
- (void)mouseEntered:(NSEvent *)event { self.hovered=YES; self.needsDisplay=YES; }
- (void)mouseExited:(NSEvent *)event { self.hovered=NO; self.needsDisplay=YES; }
- (void)drawRect:(NSRect)dirty {
    BOOL stop=self.primary;
    BOOL hot=self.enabled && self.hovered, down=self.enabled && self.highlighted;
    CGFloat x=NSMidX(self.bounds), y=NSMidY(self.bounds);
    if (_confirm) {
        NSColor *color=stop ? NSColor.whiteColor : discardRed();
        [[color colorWithAlphaComponent:down?0.30:hot?0.22:0.12] setFill];
        [[NSBezierPath bezierPathWithRoundedRect:NSInsetRect(self.bounds,1,3) xRadius:14 yRadius:14] fill];
        NSDictionary *attrs=@{NSFontAttributeName:actionFont(),
                              NSForegroundColorAttributeName:color};
        NSSize size=[self.title sizeWithAttributes:attrs];
        [self.title drawAtPoint:NSMakePoint(round(x-size.width/2),round(y-size.height/2)) withAttributes:attrs];
    } else if (stop) {
        CGFloat radius=down?13:hot?16:15;
        [(self.enabled ? recordRed() : [NSColor colorWithWhite:1 alpha:0.1]) setFill];
        [[NSBezierPath bezierPathWithOvalInRect:NSMakeRect(x-radius,y-radius,2*radius,2*radius)] fill];
        [[NSColor colorWithWhite:1 alpha:self.enabled?1:0.36] setFill];
        [[NSBezierPath bezierPathWithRoundedRect:NSMakeRect(x-5,y-5,10,10) xRadius:2 yRadius:2] fill];
    } else {
        if (hot || down) {
            [[NSColor colorWithWhite:1 alpha:down?0.22:0.12] setFill];
            [[NSBezierPath bezierPathWithOvalInRect:NSMakeRect(x-14,y-14,28,28)] fill];
        }
        NSBezierPath *cross=[NSBezierPath bezierPath];
        cross.lineCapStyle=NSLineCapStyleRound; cross.lineWidth=1.8;
        [cross moveToPoint:NSMakePoint(x-5,y-5)];[cross lineToPoint:NSMakePoint(x+5,y+5)];
        [cross moveToPoint:NSMakePoint(x-5,y+5)];[cross lineToPoint:NSMakePoint(x+5,y-5)];
        [[NSColor colorWithWhite:1 alpha:self.enabled?(hot?1:0.82):0.36] setStroke];
        [cross stroke];
    }
}
@end

@interface SKRecordStrip : NSView
@property BOOL confirming;
@end
@implementation SKRecordStrip
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }
- (BOOL)mouseDownCanMoveWindow { return YES; }
- (void)resetCursorRects {
    [self addCursorRect:GripArea cursor:NSCursor.openHandCursor];
}
- (void)drawRect:(NSRect)dirty {
    BOOL strong=NSWorkspace.sharedWorkspace.accessibilityDisplayShouldIncreaseContrast;
    CGFloat radius=(NSHeight(self.bounds)-1)/2;
    NSBezierPath *pill=[NSBezierPath bezierPathWithRoundedRect:NSInsetRect(self.bounds,0.5,0.5) xRadius:radius yRadius:radius];
    [barBackground(strong) setFill];[pill fill];
    [[NSColor colorWithWhite:1 alpha:strong?0.68:0.18] setStroke];[pill stroke];
    [[NSColor colorWithWhite:1 alpha:strong?0.85:0.44] setFill];
    for (int i=0;i<2;i++) for (int j=0;j<3;j++)
        [[NSBezierPath bezierPathWithOvalInRect:NSMakeRect(14+i*4,16+j*5,2,2)] fill];
    [[NSColor colorWithWhite:1 alpha:strong?0.55:0.20] setFill];
    NSRectFillUsingOperation(barLayout(_confirming).divider,NSCompositingOperationSourceOver);
}
@end

@interface SnapKitRecordingControls ()
@property(strong) NSPanel *bar, *border;
@property(strong) NSTextField *label;
@property(strong) SKRecordButton *finish, *discard;
@property(strong) SKRecordStrip *strip;
@property(strong) CALayer *dot;
@property(strong) NSStatusItem *status;
@property NSRect home;
@property CFTimeInterval obscuredSince;
@property void *commandTarget;
@property SKRecordCommand sendCommand;
@property(strong) id escape;
@property BOOL zh, asking, cancelling, hasProgress;
@property SKRecordStatus progress;
@end

static NSPanel *recordPanel(NSRect rect){
    NSPanel *p=[[NSPanel alloc] initWithContentRect:rect styleMask:NSWindowStyleMaskBorderless|NSWindowStyleMaskNonactivatingPanel backing:NSBackingStoreBuffered defer:NO];
    p.releasedWhenClosed=NO;p.hidesOnDeactivate=NO;p.opaque=NO;p.backgroundColor=NSColor.clearColor;
    p.canHide=NO;p.floatingPanel=YES;p.becomesKeyOnlyIfNeeded=YES;
    p.level=NSStatusWindowLevel;
    p.collectionBehavior=NSWindowCollectionBehaviorCanJoinAllSpaces|NSWindowCollectionBehaviorFullScreenAuxiliary|NSWindowCollectionBehaviorIgnoresCycle;
    return p;
}

static NSString *clockText(uint64_t seconds) {
    return [NSString stringWithFormat:@"%02llu:%02llu", seconds / 60, seconds % 60];
}

@implementation SnapKitRecordingControls
- (instancetype)initWithChinese:(BOOL)chinese target:(void *)target command:(SKRecordCommand)command {
    if ((self = [super init])) {
        _zh = chinese;
        _commandTarget = target;
        _sendCommand = command;
    }
    return self;
}

- (NSSet<NSNumber *> *)overlayWindowIDs {
    NSMutableSet *ids = [NSMutableSet setWithObject:@(_bar.windowNumber)];
    if (_border) [ids addObject:@(_border.windowNumber)];
    return ids;
}
- (NSInteger)statusWindowID { return _status.button.window.windowNumber; }

- (void)update:(SKRecordStatus)next onScreen:(NSScreen *)screen {
    [self ensureVisible:screen];
    // 迟到的帧不能重新打开停止入口，或把“正在取消”改成“正在保存”。
    if (_progress.phase == SKSaving) return;
    BOOL phaseChanged = next.phase != _progress.phase;
    // 首次更新可能是零倒计时：区分创建浮条与开始等待首帧。
    BOOL timeChanged = !_hasProgress || next.countdownSecs != _progress.countdownSecs ||
                       next.elapsedSecs != _progress.elapsedSecs || next.limitSecs != _progress.limitSecs;
    _progress = next;
    _hasProgress = YES;
    if (phaseChanged) {
        _asking = NO;
        [self refresh];
    } else if (timeChanged) {
        [self updateClock];
    }
}

- (void)updateClock {
    NSString *value;
    switch (_progress.phase) {
        case SKPreparing:
            if (!_hasProgress) {
                value = _zh ? @"准备录屏…" : @"Preparing…";
            } else if (_progress.countdownSecs) {
                value = [NSString stringWithFormat:_zh ? @"%u 秒后开始" : @"Starts in %us", _progress.countdownSecs];
            } else {
                value = _zh ? @"正在启动…" : @"Starting…";
            }
            break;
        case SKLive:
            value = clockText(_progress.elapsedSecs);
            break;
        case SKSaving:
            value = _cancelling ? (_zh ? @"正在取消…" : @"Cancelling…") : (_zh ? @"正在保存…" : @"Saving…");
            break;
    }
    NSMutableAttributedString *clock = [[NSMutableAttributedString alloc] initWithString:value attributes:@{
        NSFontAttributeName:clockFont(), NSForegroundColorAttributeName:NSColor.whiteColor}];
    if (_progress.phase == SKLive && !_asking) {
        NSString *detail = _progress.limitSecs ? [@"  /  " stringByAppendingString:clockText(_progress.limitSecs)]
                                               : (_zh ? @"   录制中" : @"   REC");
        [clock appendAttributedString:[[NSAttributedString alloc] initWithString:detail attributes:@{
            NSFontAttributeName:limitFont(), NSForegroundColorAttributeName:[NSColor colorWithWhite:1 alpha:0.66]}]];
    }
    if (clock.size.width > NSWidth(_label.frame) - ClockInset) {
        [clock addAttribute:NSFontAttributeName value:compactFont() range:NSMakeRange(0,clock.length)];
    }
    _label.attributedStringValue = clock;
}

- (void)refresh {
    BOOL live=_progress.phase==SKLive;
    self.finish.title=self.asking?(self.zh?@"继续录制":@"Continue"):(self.zh?@"结束并保存":@"Stop & save");
    self.discard.title=self.asking?(self.zh?@"确认放弃":@"Discard?"):(live?(self.zh?@"放弃…":@"Discard…"):(self.zh?@"取消":@"Cancel"));
    self.finish.enabled=live;
    self.discard.enabled=_progress.phase!=SKSaving;
    SKBarLayout layout = barLayout(_asking);
    _finish.frame = layout.finish;
    _discard.frame = layout.discard;
    _label.frame = layout.clock;
    for (SKRecordButton *b in @[_finish,_discard]) {
        b.confirm=_asking; b.hovered=NO;
        b.toolTip=b.enabled?b.title:nil;
        [b setAccessibilityLabel:b.title];
        b.needsDisplay=YES;
    }
    if (_asking) _discard.toolTip=_zh?@"确认放弃，录屏将无法恢复":@"Discard this recording permanently";
    _strip.confirming=_asking; _strip.needsDisplay=YES;
    [self updateClock];
    _dot.backgroundColor=(live?recordRed():NSColor.systemOrangeColor).CGColor;
    if (!live || NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion) {
        [_dot removeAnimationForKey:@"pulse"];
    } else if (![_dot animationForKey:@"pulse"]) {
        CABasicAnimation *pulse=[CABasicAnimation animationWithKeyPath:@"opacity"];
        pulse.fromValue=@1; pulse.toValue=@0.58; pulse.autoreverses=YES;
        pulse.duration=0.85; pulse.repeatCount=HUGE_VALF;
        pulse.timingFunction=[CAMediaTimingFunction functionWithName:kCAMediaTimingFunctionEaseInEaseOut];
        [_dot addAnimation:pulse forKey:@"pulse"];
    }
    self.status.button.enabled=live;
    self.status.button.title=live?(self.zh?@"◼ 停止并保存":@"◼ Stop & save"):
        (_progress.phase==SKSaving?(self.zh?@"保存中…":@"Saving…"):(self.zh?@"准备录屏":@"Preparing…"));
    self.status.button.toolTip=self.status.button.title;
}

- (void)systemStopped {
    // 系统停止共享：已收到首帧则保存，否则取消。是否受理由 Rust 决定。
    [self requestStop:YES];
    if (_progress.phase != SKSaving) [self requestStop:NO];
}
- (void)requestStop:(BOOL)save {
    if(_progress.phase==SKSaving || !self.commandTarget || !self.sendCommand)return;
    // 动作发生时立即和宿主、自动到限争取同一个终态，不等下一帧轮询。
    if(self.sendCommand(self.commandTarget,save)){
        _progress.phase=SKSaving;self.asking=NO;
        _cancelling = !save;
        [self refresh];
    }
}
- (void)save:(id)sender {
    if(self.asking && sender==self.finish){self.asking=NO;[self refresh];return;}
    if(_progress.phase==SKLive)[self requestStop:YES];
}
- (void)cancel:(id)sender {
    if(_progress.phase==SKLive&&!self.asking){self.asking=YES;[self refresh];return;}
    [self requestStop:NO];
}
- (void)ensureVisible:(NSScreen *)screen {
    NSRect safe=screen.visibleFrame;
    // 拖动、Dock 移位和切换全屏空间后，visible 本身并不保证用户能看到按钮。
    BOOL outside=!NSContainsRect(safe,self.bar.frame);
    BOOL missing=!self.bar.visible || !self.bar.onActiveSpace;
    if(!outside && !missing && (self.bar.occlusionState & NSWindowOcclusionStateVisible)){
        _obscuredSince=0;return;
    }
    CFTimeInterval now=CACurrentMediaTime();
    if(!_obscuredSince)_obscuredSince=now;
    if(!outside && !missing && now-_obscuredSince<0.35)return;
    NSRect target=_home;
    target.origin.x=MAX(NSMinX(safe),MIN(NSMaxX(safe)-NSWidth(target),NSMinX(target)));
    target.origin.y=MAX(NSMinY(safe),MIN(NSMaxY(safe)-NSHeight(target),NSMinY(target)));
    [_bar setFrame:target display:YES];
    [_bar orderFrontRegardless];[_bar displayIfNeeded];
    _obscuredSince=now;
}

- (void)openOnScreen:(NSScreen *)screen selection:(NSRect)selected {
    self.home = barFrame(screen.visibleFrame, selected);
    self.bar=recordPanel(self.home);
    // 控制条固定使用深色底，按钮不能继承浅色宿主的黑色标题。
    _bar.appearance=[NSAppearance appearanceNamed:NSAppearanceNameDarkAqua];
    _bar.level=NSPopUpMenuWindowLevel;
    _bar.movableByWindowBackground=YES;_bar.hasShadow=YES;_bar.ignoresMouseEvents=NO;
    _bar.title=@"SnapKit Recording";
    NSRect bounds=NSMakeRect(0,0,BarWidth,BarHeight);
    NSVisualEffectView *glass=[[NSVisualEffectView alloc] initWithFrame:bounds];
    glass.material=NSVisualEffectMaterialHUDWindow;
    glass.blendingMode=NSVisualEffectBlendingModeBehindWindow;
    glass.state=NSVisualEffectStateActive;
    glass.maskImage=[NSImage imageWithSize:bounds.size flipped:NO drawingHandler:^BOOL(NSRect rect){
        [NSColor.blackColor setFill];
        [[NSBezierPath bezierPathWithRoundedRect:rect xRadius:BarHeight/2 yRadius:BarHeight/2] fill];
        return YES;
    }];
    _bar.contentView=glass;
    _strip=[[SKRecordStrip alloc] initWithFrame:bounds];
    _strip.wantsLayer=YES;
    [glass addSubview:_strip];
    _dot=[CALayer layer];_dot.frame=IndicatorFrame;_dot.cornerRadius=NSHeight(IndicatorFrame)/2;
    [_strip.layer addSublayer:_dot];
    self.label=[NSTextField labelWithString:@""];
    _label.lineBreakMode=NSLineBreakByTruncatingTail;
    _label.maximumNumberOfLines=1;
    [_strip addSubview:_label];
    _finish=[[SKRecordButton alloc] initWithFrame:NSZeroRect];
    _discard=[[SKRecordButton alloc] initWithFrame:NSZeroRect];
    _finish.primary=YES; _finish.action=@selector(save:); _discard.action=@selector(cancel:);
    for (SKRecordButton *b in @[_finish,_discard]) {
        b.target=self; b.bordered=NO;
        [_strip addSubview:b];
    }
    self.status=[NSStatusBar.systemStatusBar statusItemWithLength:NSVariableStatusItemLength];
    self.status.button.target=self;self.status.button.action=@selector(save:);
    [self refresh];
    if(!NSEqualRects(selected,screen.frame)){
        self.border=recordPanel(selected);_border.ignoresMouseEvents=YES;_border.hasShadow=NO;
        _border.contentView.wantsLayer=YES;_border.contentView.layer.borderWidth=2;_border.contentView.layer.borderColor=NSColor.systemRedColor.CGColor;
        [_border orderFrontRegardless];
    }
    [_bar setFrame:_home display:YES];[_bar orderFrontRegardless];[_bar displayIfNeeded];
    __weak SnapKitRecordingControls *weak=self;
    self.escape=[NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskKeyDown handler:^NSEvent *(NSEvent *event){
        SnapKitRecordingControls *owner=weak;
        if(owner&&owner.progress.phase==SKPreparing&&event.keyCode==53){[owner cancel:nil];return nil;}
        return event;
    }];
}
- (void)close {
    _commandTarget=NULL;_sendCommand=NULL;
    [_dot removeAnimationForKey:@"pulse"];
    if(_escape){[NSEvent removeMonitor:_escape];_escape=nil;}
    if(_status){[NSStatusBar.systemStatusBar removeStatusItem:_status];_status=nil;}
    [_bar orderOut:nil];[_bar close];[_border close];
}
@end
