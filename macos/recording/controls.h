#pragma once
#import <AppKit/AppKit.h>
#include <stddef.h>
#include <stdint.h>

// SnapKit 私有的值类型，与 src/recording/status.rs 保持一致，单位为秒。
typedef NS_ENUM(uint32_t, SKRecordPhase) { SKPreparing = 0, SKLive = 1, SKSaving = 2 };
typedef struct {
    SKRecordPhase phase;
    uint32_t countdownSecs; // 准备阶段为 0 表示等待首帧
    uint64_t elapsedSecs;
    uint64_t limitSecs;     // 0 表示不限时
} SKRecordStatus;
_Static_assert(sizeof(SKRecordStatus) == 24 && offsetof(SKRecordStatus, countdownSecs) == 4 &&
               offsetof(SKRecordStatus, elapsedSecs) == 8 && offsetof(SKRecordStatus, limitSecs) == 16,
               "SKRecordStatus ABI mismatch");

typedef bool (*SKRecordCommand)(void *, bool);

// 仅在 AppKit 主线程使用。采集端只需传入选区、刷新状态、排除浮层和转发系统停止命令。
API_AVAILABLE(macos(12.3))
@interface SnapKitRecordingControls : NSObject
- (instancetype)initWithChinese:(BOOL)chinese target:(void *)target command:(SKRecordCommand)command;
- (void)openOnScreen:(NSScreen *)screen selection:(NSRect)selected;
- (void)update:(SKRecordStatus)progress onScreen:(NSScreen *)screen;
- (NSSet<NSNumber *> *)overlayWindowIDs;
- (NSInteger)statusWindowID;
- (void)systemStopped;
- (void)close;
@end
