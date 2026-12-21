// 独立的 AppKit 焦点回归：只给自己的合成窗口派发事件，不抓屏、不改剪贴板。
#import "../macos/panel.m"
#include <assert.h>

static int events[ColorKeyUp + 1];
static NSString *lastText;
void sk_input(uint64_t serial, size_t slot, int kind, double x, double y, const char *text) {
    assert(serial == 7 && slot == 0);
    if (kind >= 0 && kind <= ColorKeyUp) events[kind]++;
    if (text) lastText = [NSString stringWithUTF8String:text];
}

static void drain(void) {
    for (int i=0; i<10; ++i) sk_drain();
}
static NSEvent *key(NSWindow *window, unsigned short code, NSString *value, NSEventModifierFlags flags) {
    return [NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint modifierFlags:flags
        timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:window.windowNumber
        context:nil characters:value charactersIgnoringModifiers:value isARepeat:NO keyCode:code];
}

// 直接观察按下和松开产生的事件，不接入系统前台窗口，不依赖主队列的回调时序。
@interface ShortcutProbe : SnapKitMetalView
@property (strong) NSMutableArray<NSString *> *keys;
@end
@implementation ShortcutProbe
- (void)emit:(int)kind at:(NSPoint)point text:(NSString *)text {
    if (kind==ColorKeyUp) {
        [self.keys addObject:text ? [@"up:" stringByAppendingString:text] : @"cancel"];
        return;
    }
    assert(kind==Shortcut && text);
    [self.keys addObject:text];
}
@end
static void checkColorKeys(void) {
    ShortcutProbe *probe=[[ShortcutProbe alloc] initWithFrame:NSZeroRect];
    probe.keys=[NSMutableArray array];
    [probe keyDown:key(nil,8,@"c",NSEventModifierFlagCommand)];
    [probe keyDown:key(nil,8,@"c",NSEventModifierFlagControl)];
    [probe keyDown:key(nil,8,@"C",NSEventModifierFlagShift)];
    [probe keyDown:key(nil,13,@"w",NSEventModifierFlagOption)];
    assert(([probe.keys isEqualToArray:@[@"cancel",@"cancel",@"cancel",@"cancel"]]));
    [probe.keys removeAllObjects];
    [probe flagsChanged:key(nil,56,@"",NSEventModifierFlagShift)];
    [probe flagsChanged:key(nil,56,@"",0)];
    [probe keyDown:key(nil,13,@"w",0)];
    [probe keyDown:key(nil,8,@"c",0)];
    assert(([probe.keys isEqualToArray:@[@"shift",@"up:shift",@"w",@"c"]]));
    [probe.keys removeAllObjects];
    for (NSString *value in @[@"c",@"C"]) {
        [probe keyUp:[NSEvent keyEventWithType:NSEventTypeKeyUp location:NSZeroPoint
            modifierFlags:[value isEqualToString:@"C"] ? NSEventModifierFlagShift : 0
            timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:0 context:nil
            characters:value charactersIgnoringModifiers:value isARepeat:NO
            keyCode:8]];
    }
    assert(([probe.keys isEqualToArray:@[@"up:c",@"cancel"]]));
}

int main(void) { @autoreleasepool {
    // 模拟首次截图在 AppKit/GPU 准备前注册观察者。即使尚无窗口接收取消事件，
    // 切换后再返回也不应将原请求视为有效。
    void *early=sk_watch_focus(7);
    SnapKitFocusWatch *warming=(__bridge SnapKitFocusWatch *)early;
    assert(!sk_focus_changed(early));
    [warming changed:[NSNotification notificationWithName:NSWorkspaceActiveSpaceDidChangeNotification object:nil]];
    sk_release(sk_layer());
    checkColorKeys();
    drain();
    assert(events[Cancel]==1 && sk_focus_changed(early));
    events[Cancel]=0;
    sk_release(early);
    warming=nil;
    if (NSApp.active) { fprintf(stderr,"需要从其他应用前台启动此测试。\n"); return 77; }
    NSWorkspace *workspace=NSWorkspace.sharedWorkspace;
    pid_t before=workspace.frontmostApplication.processIdentifier;
    BOOL hidden=NSApp.hidden;
    void *watch=sk_watch_focus(7);
    assert(!sk_focus_changed(watch));
    void *layer=NULL;
    uint32_t display=[NSScreen.mainScreen.deviceDescription[@"NSScreenNumber"] unsignedIntValue];
    void *raw=sk_create(7,0,display,&layer);
    assert(raw && layer);
    NSPanel *panel=(__bridge NSPanel *)raw;
    [panel setFrame:NSMakeRect(120,120,360,180) display:NO];
    SnapKitMetalView *view=(SnapKitMetalView *)panel.contentView;
    sk_show(raw,true);
    drain();
    fprintf(stderr,"可见=%d 键盘焦点=%d AppKit 临时活跃=%d 前台变化=%d\n",panel.visible,panel.keyWindow,NSApp.active,workspace.frontmostApplication.processIdentifier!=before);
    // 非激活面板借用键盘时 NSApp.isActive 可为真；以系统前台应用和窗口状态为准。
    if (workspace.frontmostApplication.processIdentifier!=before || !panel.keyWindow || !panel.visible || NSApp.hidden!=hidden) {
        sk_close(raw); return 1;
    }
    assert(panel.styleMask & NSWindowStyleMaskNonactivatingPanel);
    for (NSNumber *n in @[@(NSEventTypeLeftMouseDown),@(NSEventTypeLeftMouseDragged),@(NSEventTypeLeftMouseUp),@(NSEventTypeRightMouseDown)]) {
        NSEvent *e=[NSEvent mouseEventWithType:n.unsignedIntegerValue location:NSMakePoint(30,30) modifierFlags:0
            timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:panel.windowNumber context:nil eventNumber:1 clickCount:1 pressure:1];
        [panel sendEvent:e];
    }
    [panel sendEvent:key(panel,53,@"\033",0)];
    [panel sendEvent:key(panel,36,@"\r",0)];
    assert([view performKeyEquivalent:key(panel,6,@"z",NSEventModifierFlagCommand)]);
    drain();
    assert(events[Down] && events[Move] && events[Up] && events[Cancel]);
    assert(events[Escape] && events[Confirm] && events[Shortcut] && [lastText isEqualToString:@"z"]);
    [panel sendEvent:[NSEvent mouseEventWithType:NSEventTypeLeftMouseDown location:NSMakePoint(40,40)
            modifierFlags:NSEventModifierFlagOption timestamp:NSProcessInfo.processInfo.systemUptime
            windowNumber:panel.windowNumber context:nil eventNumber:2 clickCount:1 pressure:1]];
    drain();
    assert([lastText isEqualToString:@"draw"]);
    [panel sendEvent:[NSEvent mouseEventWithType:NSEventTypeLeftMouseUp location:NSMakePoint(60,60)
            modifierFlags:0 timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:panel.windowNumber
            context:nil eventNumber:3 clickCount:1 pressure:1]];
    [panel sendEvent:key(panel,51,@"\177",0)];
    [panel sendEvent:key(panel,117,@"\uF728",0)];
    drain();
    assert(events[Delete]==2);
    sk_ime(raw,true,20,20,600,240,16,false,0xff0000,NULL);
    assert(view.editor && panel.firstResponder == view.editor);
    [view.editor setMarkedText:@"zhong" selectedRange:NSMakeRange(5,0) replacementRange:NSMakeRange(NSNotFound,0)];
    [view.editor insertText:@"中" replacementRange:NSMakeRange(NSNotFound,0)];
    drain();
    assert(events[Preedit] && events[Text] && [lastText isEqualToString:@"中"]);
    sk_ime(raw,false,0,0,0,0,0,false,0,NULL);
    assert(panel.firstResponder == view && workspace.frontmostApplication.processIdentifier == before);
    int cancels=events[Cancel];
    sk_hide(raw);
    SnapKitScrollPanel *scroll=makeScrollPanel(view, NSScreen.mainScreen, NSMakeRect(160,220,200,160),NO,NO);
    drain();
    fprintf(stderr,"长图：键盘焦点=%d 前台变化=%d 误取消=%d\n",scroll.keyWindow, workspace.frontmostApplication.processIdentifier!=before, events[Cancel]-cancels);
    BOOL scrollOK=scroll.keyWindow && workspace.frontmostApplication.processIdentifier==before && events[Cancel]==cancels;
    sk_end_tools(raw);
    sk_show(raw,true);
    drain();
    assert(panel.keyWindow);
    sk_save_as(raw);
    drain();
    NSSavePanel *save=(NSSavePanel *)view.accessory;
    CFTimeInterval readyBy=CACurrentMediaTime()+1.5;
    while(!save.keyWindow && CACurrentMediaTime()<readyBy) sk_drain();
    fprintf(stderr,"另存为：可见=%d 键盘焦点=%d 前台变化=%d 误取消=%d\n",save.visible,save.keyWindow, workspace.frontmostApplication.processIdentifier!=before, events[Cancel]-cancels);
    BOOL saveOK=save.visible && save.keyWindow && workspace.frontmostApplication.processIdentifier==before && events[Cancel]==cancels;
    [save cancel:nil];
    drain();
    sk_show(raw,true);
    drain();
    assert(panel.keyWindow);
    sk_close(raw);
    drain();
    fprintf(stderr,"关闭后：主应用激活=%d 前台变化=%d\n",NSApp.active,workspace.frontmostApplication.processIdentifier!=before);
    assert(!NSApp.active && NSApp.hidden == hidden && workspace.frontmostApplication.processIdentifier==before);
    fprintf(stderr,"取消回传=%d 误取消=%d\n",events[SavePath],events[Cancel]-cancels);
    assert(scrollOK && saveOK && events[SavePath] && events[Cancel]==cancels);
    uint8_t pixels[80*48*4]={0};
    assert(sk_pin(display,10,10,80,48,pixels));
    drain();
    assert(pins.anyObject.visible && !pins.anyObject.keyWindow);
    assert(workspace.frontmostApplication.processIdentifier==before);
    [pins.anyObject close];
    assert(!sk_focus_changed(watch));
    // 只通知测试中的观察者，绝不主动切换用户的前台应用或 Space。
    SnapKitFocusWatch *observer=(__bridge SnapKitFocusWatch *)watch;
    [observer changed:[NSNotification notificationWithName:NSWorkspaceActiveSpaceDidChangeNotification object:nil]];
    assert(sk_focus_changed(watch));
    sk_release(watch);
    drain();
    assert(events[Cancel]==cancels+1);
    @autoreleasepool {
        void *second=sk_watch_focus(7);
        SnapKitFocusWatch *w=(__bridge SnapKitFocusWatch *)second;
        NSNotification *same=[NSNotification notificationWithName:NSWorkspaceDidActivateApplicationNotification object:nil
                userInfo:@{ NSWorkspaceApplicationKey: workspace.frontmostApplication }];
        [w changed:same];
        assert(!sk_focus_changed(second));
        NSNotification *changed=[NSNotification notificationWithName:NSWorkspaceDidActivateApplicationNotification object:nil
                userInfo:@{ NSWorkspaceApplicationKey: NSRunningApplication.currentApplication }];
        [w changed:changed];
        [w changed:changed];
        assert(sk_focus_changed(second));
        sk_release(second);
    }
    drain();
    assert(events[Cancel]==cancels+2);
    puts("非激活面板、框选事件、按键、中文组合输入及焦点归还通过");
    return 0;
} }
