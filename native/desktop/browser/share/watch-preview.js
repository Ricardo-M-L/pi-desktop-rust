(() => {
  const bridge = window.ipc || window.webkit?.messageHandlers?.ipc || window.chrome?.webview
  if (!bridge || typeof bridge.postMessage !== 'function' || !document.documentElement) return
  const key = Symbol.for('pi.desktop.preview.observer')
  if (typeof window[key] === 'function') window[key]()
  const controller = new AbortController()
  const observer = new MutationObserver(changed)
  function stop() {
    observer.disconnect()
    controller.abort()
    if (window[key] === stop) delete window[key]
  }
  function changed() {
    stop()
    try { bridge.postMessage('pi-preview-invalidated') } catch {}
  }
  window[key] = stop
  for (const event of ['scroll','resize','input','pointerdown','keydown','load']) {
    window.addEventListener(event, changed, {capture:true,passive:true,signal:controller.signal})
  }
  observer.observe(document.documentElement,{attributes:true,childList:true,subtree:true,characterData:true})
})()
