// 独立的 AppKit 回归测试。仅发送本窗口事件，使用合成像素，不抓屏。
#import "../macos/panel.m"
#include <assert.h>

static NSMutableString *received;
static BOOL composed;
void sk_input(uint64_t serial, size_t slot, int kind, double x, double y, const char *text) {
    if (kind == Text) [received setString:[NSString stringWithUTF8String:text]];
    if (kind == Preedit) composed=YES;
}
static void drain(void) {
    for (int n=0; n<6; n++) sk_drain();
}
#ifdef SK_TEST_LEGACY_CURSOR
// 仅在独立测试进程中模拟 14.x 的可用性，不向 SDK 注入测试入口。
int __isPlatformVersionAtLeast(unsigned platform, unsigned major, unsigned minor, unsigned patch) {
    assert(platform == 1);
    return major < 15;
}
#endif

int main(int argc, const char **argv) { @autoreleasepool {
    BOOL cursorOnly=argc==2 && strcmp(argv[1],"--cursor-only")==0;
    // 必须走组件的启动路径，不能由测试替它准备键盘焦点。
    void *bootstrap = sk_layer();
    sk_release(bootstrap);
    NSScreen *screen=NSScreen.mainScreen;
    assert(screen);
    uint32_t display=[screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue];
    received=[NSMutableString string];
    void *layer=NULL;
    void *raw=sk_create(1,0,display,&layer);
    NSPanel *panel=(__bridge NSPanel *)raw;
    [panel setFrame:NSMakeRect(120,120,360,180) display:NO];
    SnapKitMetalView *view=(SnapKitMetalView *)panel.contentView;
    if (!cursorOnly) {
        sk_show(raw,true);
        for (int i=0; i<30 && NSApp.keyWindow!=panel; i++) drain();
        assert(panel.keyWindow && panel.visible);
    }
    // 松键停在右下角，再沿四边、四角移动。重复首个位置也要能复用上一次的光标。
    BOOL legacy=YES;
#if __MAC_OS_X_VERSION_MAX_ALLOWED >= 150000
    if (@available(macOS 15.0,*)) {
        legacy=![NSCursor respondsToSelector:@selector(frameResizeCursorFromPosition:inDirections:)];
    }
#endif
    int kinds[]={3,3,1,4,2,3,1,4,2,0};
    for (size_t i=0;i<sizeof(kinds)/sizeof(kinds[0]);i++) {
        int kind=kinds[i];
        sk_cursor(raw,kind);
        assert(view.cursorKind==kind && view.toolCursor);
        if (legacy) {
            if (kind==1) assert(view.toolCursor==NSCursor.resizeUpDownCursor);
            if (kind==2) assert(view.toolCursor==NSCursor.resizeLeftRightCursor);
            if (kind==3 || kind==4) assert(view.toolCursor==diagonalCursor(kind==3));
        }
    }
    assert(view.toolCursor==NSCursor.crosshairCursor);
#ifdef SK_TEST_LEGACY_CURSOR
    assert(legacy);
#endif
    fprintf(stderr,"缩放光标：%s\n",legacy?"旧系统回退":"系统边框");
    if (cursorOnly) { sk_close(raw); return 0; }
    [panel makeFirstResponder:nil];
    sk_ime(raw,true,100,100,600,320,16,false,0xff0000,NULL);
    SnapKitTextEditor *editor=view.editor;
    assert(editor && panel.firstResponder==editor && editor.inputContext);
    NSEvent *key=[NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint modifierFlags:0
        timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:panel.windowNumber
        context:nil characters:@"a" charactersIgnoringModifiers:@"a" isARepeat:NO keyCode:0];
    [NSApp sendEvent:key];
    drain();
    if (editor.hasMarkedText) [editor insertText:@"a" replacementRange:NSMakeRange(NSNotFound,0)];
    [editor insertText:@"b" replacementRange:NSMakeRange(NSNotFound,0)];
    [editor setMarkedText:@"zhong" selectedRange:NSMakeRange(5,0) replacementRange:NSMakeRange(NSNotFound,0)];
    drain();
    assert(composed && editor.hasMarkedText && [received isEqualToString:@"ab"]);
    [editor insertText:[[NSAttributedString alloc] initWithString:@"中"] replacementRange:NSMakeRange(NSNotFound,0)];
    drain();
    assert(!editor.hasMarkedText && [received isEqualToString:@"ab中"]);
    int coverage[2]={0};
    for(int bold=0;bold<2;bold++) {
        sk_ime(raw,true,100,100,600,320,24,bold,0xff0000,NULL);
        assert(editor.font.pointSize==24 && [editor.string isEqualToString:@"ab中"]);
        uint32_t w=0,h=0;
        assert(sk_draw_text(raw,"ab中",&w,&h,NULL));
        uint8_t *data=calloc((size_t)w*h,4);
        assert(sk_draw_text(raw,"ab中",&w,&h,data));
        for(size_t i=0;i<(size_t)w*h;i++) coverage[bold]+=data[4*i+3];
        free(data);
    }
    assert(coverage[0]>0 && coverage[1]>coverage[0]);
    [editor deleteBackward:nil];
    drain();
    assert([received isEqualToString:@"ab"]);
    NSString *prefix = [@"" stringByPaddingToLength:511 withString:@"字" startingAtIndex:0];
    editor.string = [prefix stringByAppendingString:@"\n𠀀多"];
    [editor syncText];
    drain();
    assert([editor.string isEqualToString:[prefix stringByAppendingString:@"𠀀"]]);
    assert([received isEqualToString:editor.string]);
    sk_ime(raw,false,0,0,0,0,0,false,0,NULL);
    sk_ime(raw,true,100,100,600,320,16,false,0xff0000,"原文字");
    drain();
    assert([view.editor.string isEqualToString:@"原文字"] && [received isEqualToString:@"原文字"]);
    assert(view.editor.selectedRange.location==3);
    [view.editor insertText:@"新" replacementRange:NSMakeRange(NSNotFound,0)];
    sk_ime(raw,true,100,100,600,320,24,true,0x0000ff,"原文字");
    drain();
    assert([received isEqualToString:@"原文字新"] && view.editor.font.pointSize==24);
    [view.editor deleteBackward:nil];
    drain();
    assert([received isEqualToString:@"原文字"]);
    sk_ime(raw,false,0,0,0,0,0,false,0,NULL);
    // 在选区右下角提交文字，再移到中央：原位图不能只有边缘的几个像素。
    uint32_t edgeW=0,edgeH=0,fullW=0,fullH=0;
    sk_ime(raw,true,580,310,600,320,24,false,0xff0000,"移动文字");
    drain();
    assert(sk_draw_text(raw,"移动文字",&edgeW,&edgeH,NULL));
    uint8_t *edge=calloc((size_t)edgeW*edgeH,4);
    assert(edge && sk_draw_text(raw,"移动文字",&edgeW,&edgeH,edge));
    sk_ime(raw,false,0,0,0,0,0,false,0,NULL);
    sk_ime(raw,true,60,50,600,320,24,false,0xff0000,"移动文字");
    drain();
    assert(sk_draw_text(raw,"移动文字",&fullW,&fullH,NULL));
    fprintf(stderr,"边缘位图=%ux%u，中央位图=%ux%u\n",edgeW,edgeH,fullW,fullH);
    assert(edgeW==fullW && edgeH==fullH);
    uint8_t *full=calloc((size_t)fullW*fullH,4);
    assert(full && sk_draw_text(raw,"移动文字",&fullW,&fullH,full));
    assert(!memcmp(edge,full,(size_t)fullW*fullH*4));
    BOOL visibleTail=NO;
    for(size_t y=0;y<edgeH;y++) for(size_t x=edgeW/2;x<edgeW;x++)
        if(edge[(y*edgeW+x)*4+3]) visibleTail=YES;
    assert(visibleTail);
    sk_text_canvas(raw,true);
    memset(edge,0,(size_t)edgeW*edgeH*4);
    assert(sk_draw_text(raw,"移动文字",&edgeW,&edgeH,edge));
    assert(!memcmp(edge,full,(size_t)fullW*fullH*4));
    sk_text_canvas(raw,false);
    free(edge);
    sk_ime(raw,false,0,0,0,0,0,false,0,NULL);
    uint32_t styledW=0,styledH=0;
    assert(sk_style_text(raw,"移动文字",24,false,0xff0000,&styledW,&styledH,NULL));
    assert(styledW==fullW && styledH==fullH);
    uint8_t *styled=calloc((size_t)styledW*styledH,4);
    assert(styled && sk_style_text(raw,"移动文字",24,false,0xff0000,&styledW,&styledH,styled));
    assert(!memcmp(styled,full,(size_t)fullW*fullH*4));
    assert(sk_style_text(raw,"移动文字",24,true,0x0000ff,&styledW,&styledH,NULL));
    assert(!view.editor && panel.firstResponder==view);
    free(styled);free(full);
    assert(panel.firstResponder==view && !view.editor);
    sk_close(raw);
    panel=nil;
    view=nil;
    assert(!sk_has_pins());
    for(int i=0; i<3; i++) { @autoreleasepool {
        uint8_t *data=malloc(640*360*4);
        memset(data,238,640*360*4);
        assert(sk_pin(display,120,120,640,360,data));
        free(data);
        drain();
        SnapKitPin *pin=pins.anyObject;
        assert(sk_has_pins() && pin.visible && pin.level==NSFloatingWindowLevel);
        assert(pin.canHide && !pin.hidesOnDeactivate && !pin.keyWindow);
        if (i==0) {
            [NSApp hide:nil];
            drain();
            assert(NSApp.hidden && !pin.visible && sk_has_pins());
            [NSApp unhideWithoutActivation];
            drain();
            assert(!NSApp.hidden && pin.visible && !pin.keyWindow);
        }
        assert([pin.contentView isKindOfClass:NSImageView.class]);
        NSBitmapImageRep *bitmap=(NSBitmapImageRep *)[(NSImageView *)pin.contentView image].representations.firstObject;
        assert(bitmap.bitmapData[0]==238 && bitmap.pixelsWide==640);
        [pin setContentSize:NSMakeSize(320,180)];
        [pin performClose:nil];
        drain();
        assert(!sk_has_pins());
    }}
    puts("原生回归通过：焦点恢复、普通输入、中文预编辑与提交、钉图随宿主隐藏和恢复、缩放和关闭三轮。");
    return 0;
}}
