#pragma once
#import <AppKit/AppKit.h>

// 浮条私有的点坐标、字形与颜色，不依赖宿主的主题、字号或样式表。
static const CGFloat BarWidth = 244, BarHeight = 44, BarGap = 12;
static const NSRect GripArea = {{0, 0}, {29, 44}};
static const NSRect IndicatorFrame = {{32, 18}, {8, 8}};
static const CGFloat ClockInset = 4;

typedef struct {
    NSRect clock, finish, discard, divider;
} SKBarLayout;

static inline SKBarLayout barLayout(BOOL confirming) {
    // 二次确认不移动浮条，原叉号的位置对应“继续”，避免双击误删。
    if (confirming) return (SKBarLayout){
        .clock = {{50, 12}, {48, 20}}, .divider = {{101, 12}, {1, 20}},
        .finish = {{172, 5}, {66, 34}}, .discard = {{105, 5}, {65, 34}},
    };
    return (SKBarLayout){
        .clock = {{50, 12}, {105, 20}}, .divider = {{159, 12}, {1, 20}},
        .finish = {{168, 4}, {36, 36}}, .discard = {{204, 4}, {36, 36}},
    };
}

static inline NSRect barFrame(NSRect visible, NSRect selected) {
    CGFloat y = NSMinY(selected) - BarHeight - BarGap;
    if (y < NSMinY(visible)) y = MIN(NSMaxY(visible) - BarHeight - BarGap, NSMaxY(selected) + BarGap);
    CGFloat x = round(NSMidX(selected) - BarWidth / 2);
    return NSMakeRect(MAX(NSMinX(visible), MIN(NSMaxX(visible)-BarWidth, x)),
                      MAX(NSMinY(visible), MIN(NSMaxY(visible)-BarHeight, round(y))),
                      BarWidth, BarHeight);
}

static inline NSColor *recordRed(void) {
    return [NSColor colorWithSRGBRed:1 green:0.265 blue:0.29 alpha:1];
}
static inline NSColor *discardRed(void) {
    return [NSColor colorWithSRGBRed:1 green:0.52 blue:0.52 alpha:1];
}
static inline NSColor *barBackground(BOOL strong) {
    BOOL solid = strong || NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceTransparency;
    return [NSColor colorWithSRGBRed:0.09 green:0.095 blue:0.115 alpha:solid?1:0.78];
}
static inline NSFont *actionFont(void) {
    return [NSFont systemFontOfSize:12 weight:NSFontWeightSemibold];
}
static inline NSFont *clockFont(void) {
    return [NSFont monospacedDigitSystemFontOfSize:15 weight:NSFontWeightSemibold];
}
static inline NSFont *limitFont(void) {
    return [NSFont monospacedDigitSystemFontOfSize:13 weight:NSFontWeightMedium];
}
static inline NSFont *compactFont(void) {
    return [NSFont monospacedDigitSystemFontOfSize:12 weight:NSFontWeightMedium];
}
