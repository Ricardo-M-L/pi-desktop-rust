(kind => {
  // Read the live document only when the user chooses a composer action.
  const result = {title: document.title, url: location.href, text: '', selection: '', truncated: false}
  function bounded(text, limit) {
    let end = Math.min(text.length, limit)
    if (end < text.length && end && /[\uD800-\uDBFF]/.test(text[end - 1])) end--
    return text.slice(0, end)
  }
  if (kind === 'selection') {
    result.selection = bounded(String(getSelection() || '').trim(), 20000)
  } else {
    const root = document.querySelector('main, article, [role="main"]') || document.body
    const raw = String(root?.innerText ?? root?.textContent ?? '')
    const text = raw.replace(/[ \t]+\n/g, '\n').replace(/\n{3,}/g, '\n\n').trim()
    result.truncated = text.length > 60000
    result.text = bounded(text, 60000)
  }
  return result
})
