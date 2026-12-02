(() => {
  // A one-way stream of document warnings. The host accepts bounded log entries only.
  const bridge = window.ipc || window.webkit?.messageHandlers?.ipc || window.chrome?.webview
  if (!bridge || typeof bridge.postMessage !== 'function') return
  const post = bridge.postMessage.bind(bridge)
  function record(kind, level, message, source = '') {
    try {
      post(JSON.stringify({kind, level, message: String(message).slice(0, 1800),
        source: String(source).slice(0, 1600)}))
    } catch { /* A detached frame cannot report diagnostics. */ }
  }
  function sourceLocation() {
    for (const line of String(new Error().stack || '').split('\n')) {
      const match = line.match(/((?:https?|file):\/\/.+?):(\d+):\d+\)?$/)
      if (match) return match[1] + ':' + match[2]
    }
    return ''
  }
  function display(value) {
    if (typeof value === 'string') return value.slice(0,1800)
    if (value instanceof Error) return String(value)
    if (value !== null && typeof value === 'object') return Object.prototype.toString.call(value)
    return String(value)
  }
  for (const method of ['warn','error']) {
    const original = console[method]
    if (typeof original !== 'function') continue
    console[method] = function(...args) {
      const result = Reflect.apply(original, this, args)
      try {
        const values = args.slice(0, 32).map(display)
        let message = values.shift() || ''
        message = message.replace(/%[%sdifoOc]/g, token => {
          if (token === '%%') return '%'
          if (!values.length) return token
          const v = values.shift()
          return token === '%c' ? '' : v
        })
        record('console', method === 'warn' ? 'warning' : 'error', [message,...values].join(' '), sourceLocation())
      } catch {}
      return result
    }
  }

  function fullUrl(value) {
    try { return new URL(value, document.baseURI).href } catch { return '' }
  }
  function network(method, status, url) {
    record('network', Number(status) >= 400 && Number(status) < 500 ? 'warning' : 'error',
      String(method || 'GET').toUpperCase() + ' ' + status + ' ' + url)
  }
  if (typeof window.fetch === 'function') {
    const original = window.fetch
    window.fetch = function(input, init) {
      const promise = Reflect.apply(original, this, arguments)
      let method, url
      try {
        method = init?.method || input?.method || 'GET'
        url = fullUrl(typeof input === 'string' || input instanceof URL ? input : input?.url)
      } catch { return promise }
      return promise.then(response => {
        if (response.status >= 400) network(method, response.status, response.url || url)
        return response
      }, error => {
        if (error?.name !== 'AbortError') network(method, 'request failed', url)
        throw error
      })
    }
  }

  if (typeof XMLHttpRequest !== 'undefined') {
    const details = new WeakMap()
    const open = XMLHttpRequest.prototype.open, send = XMLHttpRequest.prototype.send
    XMLHttpRequest.prototype.open = function(method, url) {
      const result = Reflect.apply(open, this, arguments)
      try { details.set(this, [String(method),fullUrl(url)]) } catch {}
      return result
    }
    XMLHttpRequest.prototype.send = function() {
      const req = details.get(this)
      if (!req) return Reflect.apply(send, this, arguments)
      const failed = () => network(req[0],'request failed',req[1])
      const done = () => {
        this.removeEventListener('error', failed)
        this.removeEventListener('timeout', failed)
        this.removeEventListener('loadend', done)
        if (this.status >= 400) network(req[0],this.status,this.responseURL || req[1])
      }
      this.addEventListener('error', failed)
      this.addEventListener('timeout', failed)
      this.addEventListener('loadend', done)
      try { return Reflect.apply(send, this, arguments) }
      catch (e) { done(); throw e }
    }
  }

  // Element errors and HTTP status when the web engine exposes Resource Timing.
  const elementFailures = new Map()
  function sameResource(url) {
    const seen = elementFailures.get(url) || 0
    elementFailures.set(url, performance.now())
    if (elementFailures.size > 200) elementFailures.delete(elementFailures.keys().next().value)
    return seen > 0 && performance.now() - seen < 100
  }
  if (typeof PerformanceObserver === 'function') {
    try {
      new PerformanceObserver(list => {
        for (const entry of list.getEntries()) {
          if (entry.responseStatus >= 400 && !['fetch','xmlhttprequest'].includes(entry.initiatorType)
              && !sameResource(entry.name)) network('GET',entry.responseStatus,entry.name)
        }
      }).observe({type:'resource',buffered:true})
    } catch {}
  }
  window.addEventListener('error', event => {
    if (event instanceof ErrorEvent) {
      record('console','error',event.message,event.filename ? event.filename + ':' + event.lineno : '')
    } else {
      const target = event.target, url = target?.currentSrc || target?.src || target?.href
      if (typeof url === 'string' && url) setTimeout(() => {
        if (sameResource(url)) return
        const entries = performance.getEntriesByName(url)
        const status = entries[entries.length-1]?.responseStatus
        if (status >= 400 || !status) network('GET',status || 'resource failed',url)
      }, 0)
    }
  }, true)
  window.addEventListener('unhandledrejection', event => {
    try { record('console','error','Unhandled promise rejection: ' + display(event.reason), sourceLocation()) } catch {}
  })
})()
