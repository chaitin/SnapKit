/// <reference types="node" />
export type CaptureActions = Partial<Record<'ocr' | 'translate' | 'share', (png: Buffer) => void | Promise<void>>>
/** 平台支持的本地工具默认显示，设为 false 可隐藏。saveAs 不影响 output: 'file'。 */
export type CaptureFeatures = Partial<Record<'scroll' | 'pin' | 'saveAs', boolean>>
type CommonOptions = {
  signal?: AbortSignal
  actions?: CaptureActions
  features?: CaptureFeatures
  tooltips?: boolean
  /** 默认开启。WASD 微调准星；框选前单按 Shift 切换 HEX/RGB，C 复制并结束。false 仅关闭本次放大镜与取色。 */
  magnifier?: boolean
  locale?: 'zh-CN' | 'en-US'
}
export type CaptureOptions = CommonOptions & (
  {output?: 'png'; path?: never} | {output: 'clipboard'; path?: never} | {output: 'file'; path: string})
export interface RecordingOptions {
  /** 主进程提供的绝对 .mp4 路径，不覆盖已有文件。 */
  path: string
  mode?: 'region' | 'display'
  cursor?: boolean
  countdownSec?: 0 | 3 | 5
  maxDurationMs?: number
  signal?: AbortSignal
  locale?: 'zh-CN' | 'en-US'
}
export interface RecordingResult {
  path: string
  width: number
  height: number
  durationMs: number
  sizeBytes: number
  reason: 'stopped' | 'limit'
}
export interface RecordingSession {
  readonly finished: Promise<RecordingResult | null>
  stop(): Promise<RecordingResult | null>
  cancel(): Promise<RecordingResult | null>
}
export interface RecordingPreviewOptions {
  /** 仅提供时才显示宿主动作，点击返回 'action'，不自动上传。 */
  actionLabel?: string
  locale?: 'zh-CN' | 'en-US'
  signal?: AbortSignal
}
export interface SnapKit {
  capabilities(): { recording: boolean }
  record(options: RecordingOptions): Promise<RecordingResult | null>
  startRecording(options: RecordingOptions): Promise<RecordingSession | null>
  /** Electron 主进程独立预览。不接管原片，保存后仍可选择宿主动作。 */
  previewRecording(video: RecordingResult, options?: RecordingPreviewOptions): Promise<'saved' | 'action' | null>
  init(): Promise<void>
  capture(options?: CommonOptions & {output?: 'png'}): Promise<Buffer | null>
  capture(options: CommonOptions & ({output: 'clipboard'} | {output: 'file'; path: string})): Promise<true | null>
  capture(options: CaptureOptions): Promise<Buffer | true | null>
  cancel(): boolean
  hasPins(): boolean
}
export declare class SnapKitError extends Error {
  readonly code: 'INVALID_ARGUMENT' | 'BUSY' | 'PERMISSION_DENIED' | 'UNAVAILABLE' | 'CAPTURE_FAILED' | 'OUTPUT_FAILED' | 'INCOMPATIBLE'
}
export declare const snapkit: SnapKit
export declare function createSnapKit(): SnapKit
export declare const version: string
