#import <AppKit/AppKit.h>
#import <QuartzCore/CAMetalLayer.h>

// 内嵌窗口仅接收自己的事件，不替换 NSApp.delegate，也不钩住宿主 sendEvent:。
extern void sk_input(uint64_t serial, size_t index, int kind, double x, double y, const char *text);
enum { Move, Down, Up, Confirm, Escape, Cancel, Shortcut, Text, Preedit, Delete, Tick, SavePath, ScrollResume, ScrollUndo, ScrollDone, Back, ScrollEdit, ColorKeyUp };
static const NSEventModifierFlags colorModifiers = NSEventModifierFlagCommand | NSEventModifierFlagControl | NSEventModifierFlagOption | NSEventModifierFlagShift;
static BOOL isColorKey(NSString *key) {
    return [key isEqualToString:@"c"];
}

@interface SnapKitOverlayPanel : NSPanel
@end
@implementation SnapKitOverlayPanel
- (BOOL)canBecomeKeyWindow {return YES;}
- (BOOL)canBecomeMainWindow {return NO;}
@end

// 让 AppKit 暂借键盘焦点，不激活宿主，也不在结束时强制激活某个旧应用。
static void configureCapturePanel(NSPanel *panel) {
    panel.hidesOnDeactivate=NO;
    panel.canHide=NO;
    panel.becomesKeyOnlyIfNeeded=NO;
    panel.collectionBehavior=NSWindowCollectionBehaviorMoveToActiveSpace |
        NSWindowCollectionBehaviorFullScreenAuxiliary | NSWindowCollectionBehaviorIgnoresCycle;
}

// 后台面板借用键盘时，宿主未必有一次真正的 resignActive。监听工作区而非
// 记录/重新激活旧应用，用户主动切换应用或 Space 时只取消本次请求。
@interface SnapKitFocusWatch : NSObject
@property uint64_t serial;
@property pid_t original;
@property (atomic) BOOL invalidated;
@end
@implementation SnapKitFocusWatch
- (void)changed:(NSNotification *)note {
    if ([note.name isEqual:NSWorkspaceDidActivateApplicationNotification]) {
        NSRunningApplication *app=note.userInfo[NSWorkspaceApplicationKey];
        if (app && app.processIdentifier==self.original) return;
    }
    if (self.invalidated) return;
    self.invalidated=YES;
    uint64_t serial=self.serial;
    dispatch_async(dispatch_get_main_queue(), ^{sk_input(serial,0,Cancel,0,0,NULL);});
}
- (void)dealloc {
    [NSWorkspace.sharedWorkspace.notificationCenter removeObserver:self];
}
@end
void *sk_watch_focus(uint64_t serial) {
    SnapKitFocusWatch *watch=[SnapKitFocusWatch new];
    watch.serial=serial;
    NSWorkspace *ws=NSWorkspace.sharedWorkspace;
    watch.original=ws.frontmostApplication.processIdentifier;
    [ws.notificationCenter addObserver:watch selector:@selector(changed:) name:NSWorkspaceDidActivateApplicationNotification object:nil];
    [ws.notificationCenter addObserver:watch selector:@selector(changed:) name:NSWorkspaceActiveSpaceDidChangeNotification object:nil];
    return (__bridge_retained void *)watch;
}
bool sk_focus_changed(void *ptr) {
    return [(__bridge SnapKitFocusWatch *)ptr invalidated];
}

@class SnapKitTextEditor;
@interface SnapKitMetalView : NSView
@property uint64_t serial;
@property size_t slot;
@property (strong) SnapKitTextEditor *editor;
@property (strong) NSPanel *accessory;
@property NSInteger cursorKind;
@property (strong) NSCursor *toolCursor;
- (void)emit:(int)kind at:(NSPoint)pt text:(NSString *)text;
@end

// 修改非顶层文字时将字形交给画布合成，AppKit 仍负责光标、选词和输入法。
@interface SnapKitTextLayout : NSLayoutManager
@property BOOL canvas;
@end
@implementation SnapKitTextLayout
- (void)drawGlyphsForGlyphRange:(NSRange)range atPoint:(NSPoint)origin {
    if (!self.canvas || self.firstTextView.hasMarkedText) [super drawGlyphsForGlyphRange:range atPoint:origin];
}
- (void)drawSnapshot:(NSRange)range atPoint:(NSPoint)origin {
    [super drawGlyphsForGlyphRange:range atPoint:origin];
}
@end

// 让系统文本控件处理输入源、组合区、选词、光标和退格。Rust 只接收已确认的整段文字。
@interface SnapKitTextEditor : NSTextView
@property (weak) SnapKitMetalView *owner;
@property CGFloat widthLimit;
@property (copy) NSString *lastValue;
@property BOOL wasMarked;
@end
@implementation SnapKitTextEditor
// 与 Selection::append_text 相同，按 Unicode 标量而不是 UTF-16 长度计算。
// 不干预输入法组合区；提交后统一可见文字、传给 Rust 的内容及最终字形。
static NSString *normalizedText(NSString *value) {
    NSMutableString *result = [NSMutableString string];
    NSUInteger count = 0;
    for (NSUInteger i = 0; i < value.length && count < 512;) {
        unichar c = [value characterAtIndex:i++];
        if (c < 32 || (c >= 127 && c <= 159)) continue;
        if (CFStringIsSurrogateHighCharacter(c)) {
            if (i >= value.length || !CFStringIsSurrogateLowCharacter([value characterAtIndex:i])) continue;
            [result appendString:[value substringWithRange:NSMakeRange(i - 1, 2)]];
            i++;
        } else if (!CFStringIsSurrogateLowCharacter(c)) {
            [result appendFormat:@"%C", c];
        } else continue;
        count++;
    }
    return result;
}
- (void)syncText {
    if (!self.owner) return;
    NSString *value = self.string;
    BOOL marked = self.hasMarkedText;
    if (!marked) {
        NSString *normalized = normalizedText(value);
        if (![value isEqualToString:normalized]) {
            NSUInteger caret = MIN(self.selectedRange.location, normalized.length);
            self.string = normalized;
            self.selectedRange = NSMakeRange(caret, 0);
            value = self.string;
            NSBeep();
        }
    }
    if (marked==self.wasMarked && [value isEqualToString:self.lastValue]) return;
    self.lastValue = value;
    self.wasMarked = marked;
    CGFloat width = [value sizeWithAttributes:@{NSFontAttributeName:self.font}].width;
    [self setFrameSize:NSMakeSize(MIN(self.widthLimit,MAX(10,ceil(width)+6)),NSHeight(self.frame))];
    if (marked) {
        [self.owner emit:Preedit at:NSZeroPoint text:@"1"];
    } else {
        [self.owner emit:Text at:NSZeroPoint text:self.lastValue];
    }
}
- (void)didChangeText {
    [super didChangeText];
    [self syncText];
}
- (void)setMarkedText:(id)value selectedRange:(NSRange)selection replacementRange:(NSRange)replacement {
    [super setMarkedText:value selectedRange:selection replacementRange:replacement];
    [self syncText];
}
- (void)unmarkText {
    [super unmarkText];
    [self syncText];
}
- (void)insertText:(id)value replacementRange:(NSRange)range {
    [super insertText:value replacementRange:range];
    [self syncText];
}
- (void)insertNewline:(id)sender {
    if (!self.hasMarkedText) [self.owner emit:Confirm at:NSZeroPoint text:nil];
}
- (void)cancelOperation:(id)sender {
    if (!self.hasMarkedText) [self.owner emit:Escape at:NSZeroPoint text:nil];
}
- (void)rightMouseDown:(NSEvent *)event { [self.owner rightMouseDown:event]; }
@end

@implementation SnapKitMetalView
- (BOOL)isFlipped { return YES; }
- (BOOL)acceptsFirstResponder {return self.editor==nil;}
- (BOOL)acceptsFirstMouse:(NSEvent *)event {return YES;}
- (CALayer *)makeBackingLayer {return [CAMetalLayer layer];}
- (void)resetCursorRects {[self addCursorRect:self.bounds cursor:self.toolCursor ?: NSCursor.crosshairCursor];}
- (void)emit:(int)kind at:(NSPoint)pt text:(NSString *)text {
    // 捕获编号而非窗口或像素。异步回调避免 NSPanel 关闭/布局时重入 Rust。
    uint64_t serial=self.serial;
    size_t slot=self.slot;
    dispatch_async(dispatch_get_main_queue(), ^{sk_input(serial,slot,kind,pt.x,pt.y,text.UTF8String);});
}
- (void)point:(NSEvent *)event kind:(int)kind {
    [self emit:kind at:event.locationInWindow text:nil];
}
- (void)mouseMoved:(NSEvent *)e {[self point:e kind:Move];}
- (void)mouseDragged:(NSEvent *)e {[self point:e kind:Move];}
- (void)mouseDown:(NSEvent *)e {
    [self.window makeKeyWindow];
    if (!self.editor) [self.window makeFirstResponder:self];
    [self emit:Down at:e.locationInWindow text:(e.modifierFlags & NSEventModifierFlagOption) ? @"draw" : nil];
}
- (void)mouseUp:(NSEvent *)e {[self point:e kind:Up];}
- (void)rightMouseDown:(NSEvent *)e {[self point:e kind:Cancel];}
- (void)cancelCapture:(NSNotification *)note {[self emit:Cancel at:NSZeroPoint text:nil];}
- (void)keyDown:(NSEvent *)e {
    if(e.keyCode==51 || e.keyCode==117){
        if (!self.editor && !e.isARepeat) [self emit:Delete at:NSZeroPoint text:nil];
    } else if(e.keyCode==36 || e.keyCode==76 || e.keyCode==53){
        if(!e.isARepeat)[self emit:e.keyCode==53?Escape:Confirm at:NSZeroPoint text:nil];
    } else if (!e.isARepeat) {
        NSString *key=e.charactersIgnoringModifiers.lowercaseString;
        if ((isColorKey(key) || (key.length==1 && [@"wasd" containsString:key]))
            && (self.editor || (e.modifierFlags & colorModifiers))) {
            [self emit:ColorKeyUp at:NSZeroPoint text:nil];
            return;
        }
        if ((e.modifierFlags & NSEventModifierFlagShift) && [key isEqualToString:@"z"]) key=@"y";
        [self emit:Shortcut at:self.window.mouseLocationOutsideOfEventStream text:key];
    }
}
- (void)flagsChanged:(NSEvent *)e {
    if (self.editor) { [super flagsChanged:e]; return; }
    NSEventModifierFlags flags=e.modifierFlags & colorModifiers;
    if ((e.keyCode==56 || e.keyCode==60) && !(flags & ~NSEventModifierFlagShift)) {
        [self emit:flags ? Shortcut : ColorKeyUp at:NSZeroPoint text:@"shift"];
    } else {
        [self emit:ColorKeyUp at:NSZeroPoint text:nil];
    }
}
- (void)keyUp:(NSEvent *)e {
    NSString *key=e.charactersIgnoringModifiers.lowercaseString;
    if (!self.editor && isColorKey(key)) {
        // 空值只撤销等待中的取色，不能把组合键当成用户确认。
        [self emit:ColorKeyUp at:NSZeroPoint text:(e.modifierFlags & colorModifiers) ? nil : key];
        return;
    }
    [super keyUp:e];
}
- (BOOL)performKeyEquivalent:(NSEvent *)e {
    if (!self.editor && (e.modifierFlags & NSEventModifierFlagCommand) && [e.charactersIgnoringModifiers.lowercaseString isEqualToString:@"z"]) {
        [self keyDown:e];return YES;
    }
    return [super performKeyEquivalent:e];
}
@end

bool sk_main(void) {return NSThread.isMainThread;}
bool sk_running(void) {return NSApp.isRunning;}
void sk_drain(void){
    @autoreleasepool {
        NSEvent *event=[NSApp nextEventMatchingMask:NSEventMaskAny untilDate:[NSDate dateWithTimeIntervalSinceNow:0.008] inMode:NSDefaultRunLoopMode dequeue:YES];
        if (event) [NSApp sendEvent:event];
        [NSApp updateWindows];
    }
}
void sk_post(void *context, void (*callback)(void *)) {
    dispatch_async(dispatch_get_main_queue(), ^{ @autoreleasepool { callback(context); } });
}
void sk_tick(uint64_t serial) {
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW,100*NSEC_PER_MSEC),dispatch_get_main_queue(), ^{sk_input(serial,0,Tick,0,0,NULL);});
}
void sk_init_timeout(uint64_t generation, void (*callback)(uint64_t)) {
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 15*NSEC_PER_SEC), dispatch_get_main_queue(), ^{
        callback(generation);
    });
}
static NSScreen *screenFor(uint32_t display){
    for(NSScreen *s in NSScreen.screens) if ([s.deviceDescription[@"NSScreenNumber"] unsignedIntValue]==display) return s;
    return nil;
}
double sk_scale(uint32_t display){return screenFor(display).backingScaleFactor;}
void *sk_layer(void){
    // 单独运行的 Rust / Node 没有宿主替它完成 AppKit 启动，面板会收不到键盘事件。
    // 已有应用（如 Electron）的生命周期与激活策略由宿主管理。
    if (!NSApp) {
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
        [NSApp finishLaunching];
    }
    return (__bridge_retained void *)[CAMetalLayer layer];
}
void sk_release(void *ptr){if(ptr) { (void)CFBridgingRelease(ptr); }}
// 内嵌窗口持有 NSPanel，winit 只公开 NSView。两者都转换成 XCap 使用的 CGWindowID。
uint32_t sk_window_number(void *ptr){
    id object=(__bridge id)ptr;
    NSWindow *window=[object isKindOfClass:NSWindow.class] ? object : [(NSView *)object window];
    NSInteger number=window.windowNumber;
    return number>0 && number<=UINT32_MAX ? (uint32_t)number : 0;
}
void *sk_create(uint64_t serial,size_t slot,uint32_t display,void **outLayer){
    NSScreen *screen=screenFor(display);
    if (!screen) return NULL;
    SnapKitOverlayPanel *panel=[[SnapKitOverlayPanel alloc] initWithContentRect:screen.frame styleMask:NSWindowStyleMaskBorderless|NSWindowStyleMaskNonactivatingPanel backing:NSBackingStoreBuffered defer:NO];
    panel.releasedWhenClosed=NO;
    panel.hasShadow=NO;
    panel.level=NSPopUpMenuWindowLevel;
    configureCapturePanel(panel);
    panel.acceptsMouseMovedEvents=YES;
    SnapKitMetalView *view=[[SnapKitMetalView alloc] initWithFrame:NSMakeRect(0,0,screen.frame.size.width,screen.frame.size.height)];
    view.serial=serial;view.slot=slot;view.wantsLayer=YES;
    view.layer.contentsScale=screen.backingScaleFactor;
    panel.contentView=view;
    [panel makeFirstResponder:view];
    [panel setFrame:screen.frame display:NO];
    [NSNotificationCenter.defaultCenter addObserver:view selector:@selector(cancelCapture:) name:NSApplicationDidResignActiveNotification object:nil];
    [NSNotificationCenter.defaultCenter addObserver:view selector:@selector(cancelCapture:) name:NSApplicationDidChangeScreenParametersNotification object:nil];
    [NSNotificationCenter.defaultCenter addObserver:view selector:@selector(cancelCapture:) name:NSWindowWillCloseNotification object:panel];
    *outLayer=(__bridge void *)view.layer;
    return (__bridge_retained void *)panel;
}
void sk_show(void *ptr,bool front){
    NSPanel *panel=(__bridge NSPanel *)ptr;
    [panel orderFrontRegardless];
    if(front) [panel makeKeyWindow];
}
// 仅在显式启用性能诊断时观察首帧，不截获任何键鼠事件，也不持有关闭的窗口。
typedef void (*SnapKitTraceCallback)(uint64_t, size_t, int);
static void traceReady(SnapKitOverlayPanel *panel,BOOL front,BOOL reported,CFTimeInterval deadline,SnapKitTraceCallback notify) {
    if (!panel || !panel.contentView) return;
    SnapKitMetalView *view=(SnapKitMetalView *)panel.contentView;
    BOOL visible=panel.visible && (panel.occlusionState & NSWindowOcclusionStateVisible);
    if (visible && !reported) {
        notify(view.serial,view.slot,0);
        reported=YES;
    }
    if (visible && (!front || panel.keyWindow)) {
        notify(view.serial,view.slot,1);
        return;
    }
    if (CACurrentMediaTime()>=deadline) { notify(view.serial,view.slot,2); return; }
    __weak SnapKitOverlayPanel *weak=panel;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW,8*NSEC_PER_MSEC),dispatch_get_main_queue(),^{
        traceReady(weak,front,reported,deadline,notify);
    });
}
void sk_trace_ready(void *ptr,bool front,SnapKitTraceCallback notify) {
    __weak SnapKitOverlayPanel *weak=(__bridge SnapKitOverlayPanel *)ptr;
    CFTimeInterval deadline=CACurrentMediaTime()+3;
    dispatch_async(dispatch_get_main_queue(), ^{traceReady(weak,front,NO,deadline,notify);});
}
// macOS 15 之前无公开的对角缩放光标，绘制带白描边的双向箭头。
static NSCursor *diagonalCursor(BOOL descending) {
    static NSCursor *cache[2];
    if (!cache[descending]) {
        NSImage *image=[NSImage imageWithSize:NSMakeSize(24,24) flipped:YES drawingHandler:^BOOL(__unused NSRect rect) {
            NSBezierPath *path=[NSBezierPath bezierPath];
            NSPoint (^point)(CGFloat,CGFloat)=^NSPoint(CGFloat x,CGFloat y) {
                return NSMakePoint(x,descending?y:24-y);
            };
            [path moveToPoint:point(5,5)]; [path lineToPoint:point(19,19)];
            [path moveToPoint:point(5,11)]; [path lineToPoint:point(5,5)]; [path lineToPoint:point(11,5)];
            [path moveToPoint:point(13,19)]; [path lineToPoint:point(19,19)]; [path lineToPoint:point(19,13)];
            [NSColor.whiteColor setStroke]; path.lineWidth=4; [path stroke];
            [NSColor.blackColor setStroke]; path.lineWidth=2; [path stroke];
            return YES;
        }];
        cache[descending]=[[NSCursor alloc] initWithImage:image hotSpot:NSMakePoint(12,12)];
    }
    return cache[descending];
}

static NSCursor *toolCursor(int kind) {
#if __MAC_OS_X_VERSION_MAX_ALLOWED >= 150000
    if (@available(macOS 15.0,*)) {
        if (kind>=1 && kind<=4 &&
            [NSCursor respondsToSelector:@selector(frameResizeCursorFromPosition:inDirections:)]) {
            const NSCursorFrameResizePosition positions[]={NSCursorFrameResizePositionTop,NSCursorFrameResizePositionLeft,NSCursorFrameResizePositionTopLeft,NSCursorFrameResizePositionTopRight};
            return [NSCursor frameResizeCursorFromPosition:positions[kind-1] inDirections:NSCursorFrameResizeDirectionsAll];
        }
    }
#endif
    switch(kind) {
        case 1: return NSCursor.resizeUpDownCursor;
        case 2: return NSCursor.resizeLeftRightCursor;
        case 3: return diagonalCursor(YES);
        case 4: return diagonalCursor(NO);
        case 5: return NSCursor.openHandCursor;
        case 6: return NSCursor.closedHandCursor;
        case 7: return NSCursor.pointingHandCursor;
        case 8: return NSCursor.arrowCursor;
        case 9: return NSCursor.IBeamCursor;
        default: return NSCursor.crosshairCursor;
    }
}
void sk_cursor(void *ptr,int kind) {
    NSPanel *panel=(__bridge NSPanel *)ptr;
    SnapKitMetalView *view=(SnapKitMetalView *)panel.contentView;
    if (view.cursorKind==kind) return;
    view.cursorKind=kind;
    view.toolCursor=toolCursor(kind);
    [panel invalidateCursorRectsForView:view];
    [view.toolCursor set];
}
static SnapKitTextEditor *makeTextEditor(NSRect rect) {
    SnapKitTextEditor *editor=[[SnapKitTextEditor alloc] initWithFrame:rect];
    [editor.textContainer replaceLayoutManager:[SnapKitTextLayout new]];
    editor.richText=NO;
    editor.drawsBackground=NO;
    editor.textContainerInset=NSZeroSize;
    editor.textContainer.lineFragmentPadding=0;
    editor.textContainer.widthTracksTextView=NO;
    editor.textContainer.containerSize=NSMakeSize(CGFLOAT_MAX,CGFLOAT_MAX);
    editor.horizontallyResizable=NO;
    editor.verticallyResizable=NO;
    return editor;
}
static NSColor *textInk(uint32_t rgb) {
    return [NSColor colorWithSRGBRed:((rgb>>16)&255)/255.0 green:((rgb>>8)&255)/255.0 blue:(rgb&255)/255.0 alpha:1];
}
void sk_text_canvas(void *ptr,bool enabled) {
    SnapKitMetalView *view=(SnapKitMetalView *)[(__bridge NSPanel *)ptr contentView];
    SnapKitTextLayout *layout=(SnapKitTextLayout *)view.editor.layoutManager;
    if (layout.canvas!=enabled) {
        layout.canvas=enabled;
        view.editor.needsDisplay=YES;
    }
}
void sk_ime(void *ptr,bool enabled,double x,double y,double right,double bottom,double size,bool bold,uint32_t rgb,const char *initial){
    NSPanel *panel=(__bridge NSPanel *)ptr;
    SnapKitMetalView *view=(SnapKitMetalView *)panel.contentView;
    SnapKitTextEditor *editor=view.editor;
    if (!enabled) {
        if (editor) {
            editor.owner=nil;
            view.editor=nil;
            [panel makeFirstResponder:view];
            [editor removeFromSuperview];
        }
        return;
    }
    CGFloat scale=panel.backingScaleFactor;
    if (!editor) {
        NSRect rect=NSMakeRect(x/scale,y/scale,10,MIN(ceil(size*1.5),MAX(1,(bottom-y)/scale)));
        editor=makeTextEditor(rect);
        editor.widthLimit=MAX(1,(right-x)/scale);
        editor.automaticTextReplacementEnabled=NO;
        editor.automaticSpellingCorrectionEnabled=NO;
        editor.automaticQuoteSubstitutionEnabled=NO;
        editor.wantsLayer=YES;
        // 只在重新打开编辑器时回填。后续同步样式不能覆盖正在输入的文字或组合区。
        if (initial && *initial) {
            editor.string=[NSString stringWithUTF8String:initial];
            editor.selectedRange=NSMakeRange(editor.string.length,0);
        }
        view.editor=editor;
        [view addSubview:editor];
    }
    if (!editor.hasMarkedText) {
        NSColor *ink=textInk(rgb);
        NSFont *font=[NSFont systemFontOfSize:size weight:bold?NSFontWeightBold:NSFontWeightRegular];
        if (![editor.font isEqual:font]) {
            editor.font=font;
            [editor setFrameSize:NSMakeSize(NSWidth(editor.frame),MIN(ceil(size*1.5),MAX(1,(bottom-y)/scale)))];
            editor.lastValue=nil;
        }
        if (![editor.textColor isEqual:ink]) {
            editor.textColor=ink;
            editor.insertionPointColor=ink;
        }
    }
    editor.owner=view;
    if (panel.firstResponder!=editor) {
        [panel makeKeyWindow];
        [panel makeFirstResponder:editor];
    }
    [editor syncText];
}
// 复用编辑框已经排好的字形；只绘制字形，不截取插入点、选区背景和输入法界面。
static bool drawTextGlyphs(SnapKitTextEditor *editor, CGFloat scale, uint32_t *w, uint32_t *h, uint8_t *rgba) {
    // 输入框只显示选区内的一部分，字形纹理必须完整，移动后才能恢复被裁掉的文字。
    CGFloat lineWidth=[editor.string sizeWithAttributes:@{NSFontAttributeName:editor.font}].width;
    uint32_t width=ceil(MAX(10,ceil(lineWidth)+6)*scale);
    uint32_t height=ceil(ceil(editor.font.pointSize*1.5)*scale);
    if (!rgba) { *w=width; *h=height; return width && height; }
    if (width!=*w || height!=*h) return false;
    CGColorSpaceRef space=CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef ctx=CGBitmapContextCreate(rgba,width,height,8,4*width,space,kCGImageAlphaPremultipliedLast|kCGBitmapByteOrder32Big);
    CGColorSpaceRelease(space);
    if (!ctx) return false;
    [NSGraphicsContext saveGraphicsState];
    @try {
        CGContextTranslateCTM(ctx,0,height);
        CGContextScaleCTM(ctx,scale,-scale);
        NSGraphicsContext.currentContext=[NSGraphicsContext graphicsContextWithCGContext:ctx flipped:YES];
        SnapKitTextLayout *layout=(SnapKitTextLayout *)editor.layoutManager;
        NSRange range=[layout glyphRangeForTextContainer:editor.textContainer];
        [layout drawSnapshot:range atPoint:editor.textContainerOrigin];
        CGContextFlush(ctx);
        return range.length>0;
    } @catch (NSException *exception) {
        return false;
    } @finally {
        [NSGraphicsContext restoreGraphicsState];
        CGContextRelease(ctx);
    }
}
bool sk_draw_text(void *ptr, const char *text, uint32_t *w, uint32_t *h, uint8_t *rgba) {
    SnapKitMetalView *view=(SnapKitMetalView *)[(__bridge NSPanel *)ptr contentView];
    SnapKitTextEditor *editor=view.editor;
    if (!editor || editor.hasMarkedText || ![editor.string isEqualToString:[NSString stringWithUTF8String:text]]) return false;
    return drawTextGlyphs(editor,editor.window.backingScaleFactor,w,h,rgba);
}
// 单击后改样式不创建可见输入框，也不转移键盘焦点。
bool sk_style_text(void *ptr,const char *text,double size,bool bold,uint32_t rgb,uint32_t *w,uint32_t *h,uint8_t *rgba) {
    @try {
        SnapKitTextEditor *editor=makeTextEditor(NSMakeRect(0,0,10,ceil(size*1.5)));
        editor.widthLimit=CGFLOAT_MAX;
        editor.string=[NSString stringWithUTF8String:text];
        editor.font=[NSFont systemFontOfSize:size weight:bold?NSFontWeightBold:NSFontWeightRegular];
        editor.textColor=textInk(rgb);
        return drawTextGlyphs(editor,[(__bridge NSPanel *)ptr backingScaleFactor],w,h,rgba);
    } @catch (NSException *exception) { return false; }
}
#import "scroll.inc"

void sk_hide(void *ptr) { [(__bridge NSPanel *)ptr orderOut:nil]; }
void sk_save_as(void *ptr) {
    NSPanel *panel=(__bridge NSPanel *)ptr;
    SnapKitMetalView *view=(SnapKitMetalView *)panel.contentView;
    NSSavePanel *save=NSSavePanel.savePanel;
    view.accessory=save;
    save.nameFieldStringValue=@"截图.png";
    save.message=@"将选区另存为 PNG，请使用未占用的文件名";
    save.level=NSPopUpMenuWindowLevel+1;
    // 使用仍持有键盘的截图面板作为父窗口。独立的保存框在后台可能可见但无法输入。
    [save beginSheetModalForWindow:panel completionHandler:^(NSModalResponse result){
        view.accessory=nil;
        NSString *path=result==NSModalResponseOK?save.URL.path:nil;
        if(path && ![path.pathExtension.lowercaseString isEqualToString:@"png"]) path=[path stringByAppendingPathExtension:@"png"];
        [view emit:SavePath at:NSZeroPoint text:path];
    }];
}
void sk_end_tools(void *ptr) {
    SnapKitMetalView *view=(SnapKitMetalView *)[(__bridge NSPanel *)ptr contentView];
    NSPanel *accessory=view.accessory;
    view.accessory=nil;
    if ([accessory isKindOfClass:NSSavePanel.class]) [(NSSavePanel *)accessory cancel:nil];
    else [accessory close];
}

@interface SnapKitPin : NSPanel
@end
static NSMutableSet<SnapKitPin *> *pins;
bool sk_has_pins(void) { return NSThread.isMainThread && pins.count>0; }
@implementation SnapKitPin
- (BOOL)canBecomeKeyWindow { return YES; }
- (void)cancelOperation:(id)sender { [self close]; }
- (void)close { [super close]; [pins removeObject:self]; }
@end

static bool showPin(uint32_t display, double x, double y, uint32_t w, uint32_t h, const uint8_t *rgba) {
    NSScreen *screen=screenFor(display);
    if (!screen || !w || !h || !rgba) return false;
    NSBitmapImageRep *bitmap=[[NSBitmapImageRep alloc] initWithBitmapDataPlanes:NULL pixelsWide:w pixelsHigh:h bitsPerSample:8 samplesPerPixel:4 hasAlpha:YES isPlanar:NO colorSpaceName:NSDeviceRGBColorSpace bitmapFormat:NSBitmapFormatAlphaNonpremultiplied bytesPerRow:w*4 bitsPerPixel:32];
    if (!bitmap.bitmapData || bitmap.bytesPerRow != (NSInteger)w*4) return false;
    memcpy(bitmap.bitmapData,rgba,(size_t)w*h*4);
    CGFloat scale=screen.backingScaleFactor;
    NSRect bounds=screen.visibleFrame;
    CGFloat ratio=MIN(1./scale,MIN(bounds.size.width*0.9/w,bounds.size.height*0.85/h));
    NSSize size=NSMakeSize(w*ratio,h*ratio);
    NSImage *image=[[NSImage alloc] initWithSize:size];
    [image addRepresentation:bitmap];
    NSRect rect=NSMakeRect(NSMinX(screen.frame)+x/scale,NSMaxY(screen.frame)-y/scale-size.height,size.width,size.height);
    SnapKitPin *pin=[[SnapKitPin alloc] initWithContentRect:rect styleMask:NSWindowStyleMaskTitled|NSWindowStyleMaskClosable|NSWindowStyleMaskResizable|NSWindowStyleMaskUtilityWindow|NSWindowStyleMaskNonactivatingPanel backing:NSBackingStoreBuffered defer:NO];
    pin.title=@"截图 · 置顶";
    pin.releasedWhenClosed=NO;
    pin.level=NSFloatingWindowLevel;
    // 钉图不是临时截图面板：切换应用仍置顶，但用户隐藏宿主时必须一起隐藏。
    pin.hidesOnDeactivate=NO;
    pin.canHide=YES;
    pin.movableByWindowBackground=YES;
    NSImageView *content=[[NSImageView alloc] initWithFrame:NSMakeRect(0,0,size.width,size.height)];
    content.image=image;
    content.imageScaling=NSImageScaleProportionallyUpOrDown;
    pin.contentView=content;
    pin.contentAspectRatio=size;
    [pin setFrame:[pin constrainFrameRect:pin.frame toScreen:screen] display:NO];
    if (!pins) pins=[NSMutableSet set];
    [pin orderFrontRegardless];
    [pins addObject:pin];
    return true;
}
bool sk_pin(uint32_t display, double x, double y, uint32_t w, uint32_t h, const uint8_t *rgba) {
    if (!NSThread.isMainThread) return false;
    // AppKit 异常不能穿过 Rust / Node 的调用栈。
    @try {
        return showPin(display,x,y,w,h,rgba);
    } @catch (NSException *exception) {
        NSLog(@"SnapKit: 创建置顶窗口失败 (%@)",exception.name);
        return false;
    }
}
void sk_close(void *ptr){
    sk_end_tools(ptr);
    NSPanel *panel=CFBridgingRelease(ptr);
    [NSNotificationCenter.defaultCenter removeObserver:panel.contentView];
    [panel orderOut:nil];[panel close];
}
