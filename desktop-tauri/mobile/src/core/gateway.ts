import { registerPlugin } from '@capacitor/core'
import { nativePlatform } from './servers'

/**
 * 本机网关：Android 包内跑着一份完整的 Agent2API 服务端（Rust 编译的 .so，
 * 由前台服务托管）。它和电脑上的网关是同一个程序，账号、Key、转发规则、
 * 插件全部同构 —— 区别只是数据目录在 App 私有空间。
 */

export const DEFAULT_GATEWAY_PORT = 3065

export type GatewayStatus = {
  /** 原生库是否加载成功。false 时 error 里有原因（ABI 没打进包 / 缺符号）。 */
  available: boolean
  running: boolean
  port: number
  /** 当前 Wi-Fi 的 IPv4，没有就是 null。 */
  lanAddress: string | null
  error?: string
}

type NativeGateway = {
  start(options: { port?: number }): Promise<void>
  stop(): Promise<void>
  status(): Promise<GatewayStatus>
}

const Gateway = registerPlugin<NativeGateway>('Gateway')

/**
 * 只有 Android 原生包支持。Web 版和 iOS 上没有这个插件，
 * 直接调用会抛「not implemented」。
 */
export function gatewaySupported(): boolean {
  return nativePlatform() === 'android'
}

export async function readGatewayStatus(): Promise<GatewayStatus> {
  return Gateway.status()
}

export async function startGateway(port = DEFAULT_GATEWAY_PORT): Promise<void> {
  await Gateway.start({ port })
}

export async function stopGateway(): Promise<void> {
  await Gateway.stop()
}

/** 局域网设备访问本机网关用的地址；还没连 Wi-Fi 时返回 null。 */
export function gatewayLanBase(status: GatewayStatus): string | null {
  if (!status.running || !status.lanAddress) return null
  return `http://${status.lanAddress}:${status.port}`
}

/** App 自己访问本机网关用的地址（永远走回环，不受 Wi-Fi 影响）。 */
export function gatewayLoopbackBase(status: GatewayStatus): string {
  return `http://127.0.0.1:${status.port}`
}
