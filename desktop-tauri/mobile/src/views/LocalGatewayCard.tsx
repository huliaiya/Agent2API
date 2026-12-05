import { useCallback, useEffect, useState } from 'react'
import { copyText } from '../core/format'
import {
  DEFAULT_GATEWAY_PORT,
  gatewayLanBase,
  gatewayLoopbackBase,
  gatewaySupported,
  readGatewayStatus,
  startGateway,
  stopGateway,
  type GatewayStatus,
} from '../core/gateway'
import { t } from '../core/i18n'
import { saveServer, setActiveServer } from '../core/servers'
import { store } from '../core/store'
import { CommonSwitch, ListGroup, ListItem, SectionHeader, TonalChip } from '../ui/components'

const POLL_MS = 5000

function reason(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

/**
 * 「在这台手机上跑网关」的开关卡片。只在 Android 原生包里出现 ——
 * 网页版和 iOS 上没有对应的 .so。
 */
export function LocalGatewayCard() {
  const [status, setStatus] = useState<GatewayStatus | null>(null)
  const [busy, setBusy] = useState(false)

  const refresh = useCallback(async () => {
    try {
      setStatus(await readGatewayStatus())
    } catch (error) {
      setStatus({
        available: false,
        running: false,
        port: DEFAULT_GATEWAY_PORT,
        lanAddress: null,
        error: reason(error),
      })
    }
  }, [])

  useEffect(() => {
    if (!gatewaySupported()) return
    void refresh()
    // 系统可能随时回收前台服务，界面不能只信自己上一次的操作结果。
    const timer = window.setInterval(() => void refresh(), POLL_MS)
    return () => window.clearInterval(timer)
  }, [refresh])

  if (!gatewaySupported()) return null

  const running = status?.running ?? false
  const lanBase = status ? gatewayLanBase(status) : null
  const blocked = !status || !status.available || busy

  const toggle = async (next: boolean) => {
    setBusy(true)
    try {
      if (next) {
        await startGateway(status?.port || DEFAULT_GATEWAY_PORT)
      } else {
        await stopGateway()
      }
      await refresh()
      store.toast(next ? t('本机网关已启动') : t('本机网关已停止'), 'success')
    } catch (error) {
      store.toast(reason(error), 'danger')
    } finally {
      setBusy(false)
    }
  }

  const copyLan = async () => {
    if (!lanBase) return
    const ok = await copyText(lanBase)
    store.toast(ok ? t('已复制局域网地址') : t('复制失败'), ok ? 'success' : 'danger')
  }

  const useAsServer = () => {
    if (!status) return
    const entry = saveServer({ name: t('本机网关'), base: `127.0.0.1:${status.port}` })
    setActiveServer(entry.id)
    store.toast(t('已切到本机网关，去面板建一个 Key 就能用'), 'success')
  }

  return (
    <>
      <SectionHeader
        title={t('本机网关')}
        trailing={
          <TonalChip
            tone={!status ? 'neutral' : !status.available ? 'danger' : running ? 'success' : 'neutral'}
          >
            {!status ? t('读取中') : !status.available ? t('不可用') : running ? t('运行中') : t('已停止')}
          </TonalChip>
        }
      />
      <ListGroup>
        <ListItem
          icon='bolt'
          title={t('在这台手机上运行网关')}
          subtitle={
            status && !status.available
              ? status.error || t('原生网关库未加载')
              : running
                ? lanBase || t('已启动，但当前没有 Wi-Fi 地址')
                : t('让同一 Wi-Fi 下的设备连到本机，不用开电脑')
          }
          trailing={<CommonSwitch checked={running} disabled={blocked} onChange={next => void toggle(next)} />}
        />
        {running ? (
          <>
            <ListItem
              icon='copy'
              title={t('复制局域网地址')}
              subtitle={lanBase || t('未连 Wi-Fi')}
              onClick={() => void copyLan()}
            />
            <ListItem
              icon='link'
              title={t('把本机设为当前网关')}
              subtitle={status ? gatewayLoopbackBase(status) : ''}
              onClick={useAsServer}
            />
          </>
        ) : null}
      </ListGroup>
    </>
  )
}
