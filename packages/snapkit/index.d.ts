/// <reference types="node" />
export type CaptureActions = Partial<Record<'ocr' | 'translate' | 'share', (png: Buffer) => void | Promise<void>>>
/** 平台支持的本地工具默认显示，设为 false 可隐藏。saveAs 不影响 output: 'file'。 */
export type CaptureFeatures = Partial<Record<'scroll' | 'pin' | 'saveAs', boolean>>
type CommonOptions = {
  signal?: AbortSignal
  actions?: CaptureActions
  features?: CaptureFeatures
  tooltips?: boolean
  /** 默认开启，传 false 仅关闭本次放大镜与取色。框选前，H / R 分别复制 HEX / RGB 文字并结束本次请求。 */
  magnifier?: boolean
  locale?: 'zh-CN' | 'en-US'
}
export type CaptureOptions = CommonOptions & (
  {output?: 'png'; path?: never} | {output: 'clipboard'; path?: never} | {output: 'file'; path: string})
export interface SnapKit {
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
