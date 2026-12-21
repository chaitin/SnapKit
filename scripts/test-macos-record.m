// 仅对测试进程的面板、按钮、状态项发事件。不开启 SCStream，不读取桌面像素。
#import "../macos/record.m"
// 此脚本单独编译，导入控件实现以检查私有视图，不向宿主公开测试入口。
#import "../macos/recording/controls.m"
#include <stdio.h>

bool sk_scroll_copy(void *buffer,uint8_t *dst,uint32_t w,uint32_t h){abort();}
static bool command(void *target,bool save){*(int *)target=save?1:2;return true;}
// 只绘制测试视图，确保深浅色宿主里都能辨认图标、时间和确认文案。
static BOOL hasLightContent(NSView *button) {
    NSView *view=button.superview;
    NSRect area=NSInsetRect(button.frame,12,9);
    NSBitmapImageRep *bitmap=[view bitmapImageRepForCachingDisplayInRect:area];
    [view cacheDisplayInRect:area toBitmapImageRep:bitmap];
    for(NSInteger y=0;y<bitmap.pixelsHigh;y++) for(NSInteger x=0;x<bitmap.pixelsWide;x++) {
        NSColor *c=[[bitmap colorAtX:x y:y] colorUsingColorSpace:NSColorSpace.sRGBColorSpace];
        if(c.alphaComponent>0.8 && c.redComponent>0.65 && c.greenComponent>0.65 && c.blueComponent>0.65)return YES;
    }
    return NO;
}
static void drain(void) {
    for(int i=0;i<10;i++){
        NSEvent *e=[NSApp nextEventMatchingMask:NSEventMaskAny untilDate:[NSDate dateWithTimeIntervalSinceNow:0.01] inMode:NSDefaultRunLoopMode dequeue:YES];
        if(e)[NSApp sendEvent:e];
        [NSApp updateWindows];
    }
}
#define CHECK(cond) do { if(!(cond)){ fprintf(stderr,"失败：%s (行 %d)\n",#cond,__LINE__);return 1;} }while(0)
int main(void){@autoreleasepool {
    if(@available(macOS 12.3,*)){
        [NSApplication sharedApplication];[NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];[NSApp finishLaunching];
        NSApp.appearance=[NSAppearance appearanceNamed:NSAppearanceNameAqua];
        NSScreen *screen=NSScreen.mainScreen; CHECK(screen);
        int action=0;
        SnapKitRecordingControls *r=[[SnapKitRecordingControls alloc] initWithChinese:YES target:&action command:command];
        NSRect region=NSMakeRect(NSMinX(screen.frame)+10,NSMaxY(screen.frame)-130,210,120);
        [r openOnScreen:screen selection:region];drain();
        CHECK([r.label.stringValue isEqualToString:@"准备录屏…"]);
        CHECK([NSApp.appearance.name isEqualToString:NSAppearanceNameAqua]);
        CHECK([r.overlayWindowIDs containsObject:@(r.bar.windowNumber)]);
        CHECK([r.overlayWindowIDs containsObject:@(r.border.windowNumber)]);
        fprintf(stderr,"浮层：可见=%d 可隐藏=%d 可点=%d 在当前空间=%d 窗口=%s\n",r.bar.visible,r.bar.canHide,!r.bar.ignoresMouseEvents,r.bar.onActiveSpace,NSStringFromRect(r.bar.frame).UTF8String);
        CHECK(r.bar.visible && !r.bar.canHide && !r.bar.ignoresMouseEvents);
        CHECK(NSContainsRect(screen.visibleFrame,r.bar.frame));
        CHECK(r.bar.level>r.border.level);
        CHECK([r respondsToSelector:@selector(status)]);
        CHECK(r.status.button && !r.status.button.enabled);
        [r update:(SKRecordStatus){.phase=SKPreparing,.countdownSecs=3} onScreen:screen];
        CHECK([r.label.stringValue isEqualToString:@"3 秒后开始"]);
        [r update:(SKRecordStatus){.phase=SKPreparing} onScreen:screen];
        CHECK([r.label.stringValue isEqualToString:@"正在启动…"] && !r.finish.enabled);
        SKRecordStatus live={.phase=SKLive,.elapsedSecs=23,.limitSecs=60};
        [r update:live onScreen:screen];
        CHECK([r.label.stringValue isEqualToString:@"00:23  /  01:00"]);
        CHECK([r.finish.accessibilityLabel isEqualToString:@"结束并保存"]);
        CHECK([r.discard.accessibilityLabel isEqualToString:@"放弃…"]);
        CHECK(r.finish.enabled && r.status.button.enabled);
        for(NSAppearanceName name in @[NSAppearanceNameAqua,NSAppearanceNameDarkAqua]) {
            NSApp.appearance=[NSAppearance appearanceNamed:name];drain();
            CHECK(hasLightContent(r.finish) && hasLightContent(r.discard) && hasLightContent(r.label));
            NSPoint closePoint=NSMakePoint(NSMidX(r.discard.frame),NSMidY(r.discard.frame));
            [r.discard performClick:nil];drain();
            CHECK(action==0 && r.asking && !NSPointInRect(closePoint,r.discard.frame));
            CHECK([r.finish.accessibilityLabel isEqualToString:@"继续录制"]);
            CHECK(hasLightContent(r.finish) && hasLightContent(r.discard));
            live.elapsedSecs++;
            [r update:live onScreen:screen];
            CHECK([r.label.stringValue isEqualToString:clockText(live.elapsedSecs)]);
            [r.finish performClick:nil];CHECK(action==0 && !r.asking);
            CHECK([r.label.stringValue hasSuffix:@"01:00"]);
        }
        // 时间未变化时同样需要修复不可见或越界的浮条。
        [r.bar orderOut:nil];[r update:live onScreen:screen];drain();CHECK(r.bar.visible);
        [r.bar setFrameOrigin:NSMakePoint(NSMaxX(screen.frame)+500,NSMaxY(screen.frame)+500)];
        [r update:live onScreen:screen];CHECK(NSContainsRect(screen.visibleFrame,r.bar.frame));
        [r.finish performClick:nil];CHECK(action==1 && !r.discard.enabled);
        [r update:live onScreen:screen];
        CHECK(!r.finish.enabled && [r.label.stringValue isEqualToString:@"正在保存…"]);
        [r close];CHECK(!r.status && !r.bar.visible && !r.commandTarget);
        for(int i=0;i<3;i++) {
            action=0;
            SKRecording *source=[SKRecording new];
            source.controls=[[SnapKitRecordingControls alloc] initWithChinese:NO target:&action command:command];
            r=source.controls;
            [r openOnScreen:screen selection:screen.frame];
            CHECK(r.overlayWindowIDs.count==1 && !r.border);
            CHECK([r.label.stringValue isEqualToString:@"Preparing…"]);
            [r update:(SKRecordStatus){.phase=SKPreparing} onScreen:screen];
            CHECK([r.label.stringValue isEqualToString:@"Starting…"] && !r.finish.enabled);
            [r update:(SKRecordStatus){.phase=SKLive,.elapsedSecs=125} onScreen:screen];
            CHECK([r.label.stringValue isEqualToString:@"02:05   REC"]);
            if (i==0) {
                [r.bar orderOut:nil];[r.status.button performClick:nil];CHECK(action==1);
            } else if (i==1) {
                [r.discard performClick:nil];CHECK(action==0);[r.discard performClick:nil];CHECK(action==2);
                CHECK([r.label.stringValue isEqualToString:@"Cancelling…"]);
            } else {
                [source stream:(SCStream *)(id)[NSObject new] didStopWithError:[NSError errorWithDomain:SCStreamErrorDomain code:SCStreamErrorUserStopped userInfo:nil]];
                drain();CHECK(action==1 && !source.failed);
            }
            [r close];CHECK(!r.status && !r.bar.visible && !r.commandTarget);
        }
        fprintf(stderr,"结构化计时、面板排除、窗口归位、停止、确认放弃和清理通过\n");
        return 0;
    }
    return 77;
}}
