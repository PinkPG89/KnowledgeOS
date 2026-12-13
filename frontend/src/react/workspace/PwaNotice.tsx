import { useEffect, useRef, useState } from 'react'

type Notice = 'offline-ready' | 'update-available' | 'registration-failed' | 'update-failed'

export default function PwaNotice({ dirty }: { dirty: boolean }) {
  const [notice, setNotice] = useState<Notice | null>(null)
  const update = useRef<((reloadPage?: boolean) => Promise<void>) | null>(null)

  useEffect(() => {
    let active = true
    const show = (status: Notice) => {
      if (active) setNotice(status)
    }

    void import('virtual:pwa-register')
      .then(({ registerSW }) => {
        if (!active) return
        update.current = registerSW({
          immediate: true,
          onOfflineReady: () => show('offline-ready'),
          onNeedRefresh: () => show('update-available'),
          onRegisterError: () => show('registration-failed'),
        })
      })
      .catch(() => show('registration-failed'))

    return () => {
      active = false
    }
  }, [])

  async function applyUpdate() {
    if (dirty && !window.confirm('저장하지 않은 변경이 있습니다. 지금 업데이트하시겠습니까?'))
      return
    try {
      await update.current?.(true)
    } catch {
      setNotice('update-failed')
    }
  }

  if (!notice) return null

  return (
    <aside className="workspace-notice" aria-live="polite" aria-label="애플리케이션 상태">
      {notice === 'update-available' || notice === 'update-failed' ? (
        <>
          <span>
            {notice === 'update-failed'
              ? '업데이트를 완료하지 못했습니다.'
              : '새 버전이 준비됐습니다.'}
          </span>
          <button type="button" onClick={() => void applyUpdate()}>
            업데이트
          </button>
        </>
      ) : (
        <>
          <span>
            {notice === 'offline-ready'
              ? '오프라인에서 작업 화면을 열 수 있습니다.'
              : '오프라인 준비에 실패했습니다.'}
          </span>
          <button type="button" onClick={() => setNotice(null)}>
            확인
          </button>
        </>
      )}
    </aside>
  )
}
