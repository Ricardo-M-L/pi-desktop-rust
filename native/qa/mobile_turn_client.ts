import assert from 'node:assert/strict'
import { existsSync, readFileSync, writeFileSync } from 'node:fs'
import { setTimeout as delay } from 'node:timers/promises'
import { createInterface } from 'node:readline'
import { base64UrlDecode, decodePairLink, REMOTE_EVENTS, REMOTE_METHODS } from '@shared/remote'
import { generateKeyPair } from '@shared/remote/crypto'
import { NodeRemoteClient } from '../../src/main/remote/testing/node-client'

const offer = decodePairLink(readFileSync(process.env.PI_MOBILE_TEST_LINK!, 'utf8'))
assert.ok(offer)
const client = new NodeRemoteClient(generateKeyPair(), 'Resource test companion')
const endpoint = new URL(offer.endpoints[0])
endpoint.hostname = '127.0.0.1'
await client.connect(endpoint.href, base64UrlDecode(offer.hostPub), offer.pairToken)
try {
  const hello = await client.call('host.hello', {
    app: { name: 'Pi Mobile', version: 'fixture', platform: 'android' },
    caps: { templates: [], piUi: [], uiKinds: process.env.PI_MOBILE_TEST_IMAGE_REVIEW ? ["image_review"] : process.env.PI_MOBILE_TEST_FORM ? ["ask_user_question"] : process.env.PI_MOBILE_TEST_QUESTION ? ["confirm","notify"] : [] },
  })
  assert.equal(hello.role, 'operator')
  let key = process.env.PI_MOBILE_TEST_SESSION
  const projectId = process.env.PI_MOBILE_TEST_CREATE_PROJECT
  const list = REMOTE_METHODS['session.watchList'].result.parse(await client.call('session.watchList', {}))
  const open = () => client.call('session.open', {sessionKey: key!})
  if (projectId) {
    assert.deepEqual(list.sessions, [])
  } else {
    assert.ok(key && list.sessions.some(s => s.sessionKey === key))
    await open()
  }
  const lines = createInterface({input: process.stdin})
  process.stdout.write('READY\n')
  const input = lines[Symbol.asyncIterator]()
  const {value: inputText, done} = await input.next()
  let text=inputText
  assert.ok(!done && text)
  if (projectId) {
    key = REMOTE_METHODS['session.create'].result.parse(await client.call('session.create', {projectId})).sessionKey
    assert.deepEqual(REMOTE_METHODS['session.open'].result.parse(await open()).turns, [])
  }
  assert.ok(key)
  async function rename(title: string) {
    const result = REMOTE_METHODS['session.rename'].result.parse(
      await client.call('session.rename',{sessionKey:key!,title:'  '+title+'  '}))
    assert.equal(result.title,title)
    const current=REMOTE_METHODS['session.open'].result.parse(await open())
    assert.equal(current.title,title)
    return current
  }
  async function review(scope: 'git'|'turn', extra: {path?: string,turnId?: string} = {}) {
    return REMOTE_METHODS['review.diff'].result.parse(await client.call('review.diff',{sessionKey:key!,scope,...extra}))
  }
  if (process.env.PI_MOBILE_TEST_FILES) {
    const files = async (path: string) => REMOTE_METHODS['file.list'].result.parse(
      await client.call('file.list', {sessionKey:key!, path}))
    const read = async (path: string) => REMOTE_METHODS['file.read'].result.parse(
      await client.call('file.read', {sessionKey:key!, path}))
    assert.ok((await files('.')).entries.some(entry => entry.path === 'src' && entry.dir))
    assert.ok((await files('src')).entries.some(entry => entry.path === 'src/settings.rs' && !entry.dir))
    assert.ok((await read('src/settings.rs')).content.includes('retries: 3'))
    assert.deepEqual(await read('preview.bin'), {path:'preview.bin', content:'', size:0, truncated:false, binary:true})
  }
  if (process.env.PI_MOBILE_TEST_REVIEW) {
    const list = await review('git')
    assert.equal(list.branch,'main')
    assert.equal(list.file,undefined)
    assert.ok(list.files.some(f => f.path === 'src/settings.rs' && f.add === 1 && f.del === 1))
    const patch = await review('git',{path:'src/settings.rs'})
    assert.ok(patch.file?.lines.some(l=>l.k==='add' && l.s.includes('retries: 3')))
    assert.ok(patch.file?.lines.some(l=>l.k==='del' && l.s.includes('retries: 1')))
    assert.equal((await review('git',{path:'docs/retry-policy.md'})).file?.lines.length,3)
  }
  if (process.env.PI_MOBILE_TEST_COMMANDS) {
    const rows = REMOTE_METHODS['command.list'].result.parse(await client.call('command.list',{sessionKey:key})).commands
    assert.deepEqual(rows.find(c => c.name === '/brief'), {name:'/brief',description:'Prepare a project brief',category:'prompt'})
    assert.ok(rows.some(c => c.name === '/skill:pdf' && c.category === 'skill'))
  }
  if (process.env.PI_MOBILE_TEST_TOOLS) {
    const catalog = async () => REMOTE_METHODS['capability.list'].result.parse(await client.call('capability.list',{sessionKey:key})).capabilities
    const before = await catalog()
    for (const id of ['pi-ui','canvas']) {
      assert.ok(before.some(c=>c.id===id && c.available && !c.enabled))
      await client.call('capability.set',{sessionKey:key,id,on:true})
    }
    assert.deepEqual((await catalog()).filter(c=>c.enabled).map(c=>c.id).sort(),['canvas','pi-ui'])
    assert.deepEqual(await client.call('settings.cacheWarming.set',{mode:'off'}),{mode:'off'})
    assert.deepEqual(await client.call('settings.cacheWarming.get',{}),{mode:'off'})
  }
  if (process.env.PI_MOBILE_TEST_MODELS) {
    const models = async () => REMOTE_METHODS['model.list'].result.parse(await client.call('model.list', {sessionKey:key!}))
    assert.ok((await models()).models.some(m=>m.id==='mock/atlas/reasoning'))
    const selected = await client.call('model.set',{sessionKey:key,modelId:'mock/atlas/reasoning'})
    assert.deepEqual(selected,{model:'mock/atlas/reasoning'})
    await client.waitFor(event => {
      if (event.m !== 'settings.changed') return false
      const change = REMOTE_EVENTS['settings.changed'].parse(event.p)
      return change.key === 'models' && change.sessionKey === key
    })
    const updated=await models()
    if (process.env.PI_MOBILE_CHECK_LIVE_STATE || updated.current) assert.equal(updated.current,'mock/atlas/reasoning')
    assert.ok(updated.availableThinking.includes('high'))
    assert.deepEqual(await client.call('thinking.set',{sessionKey:key,level:'high'}),{level:'high'})
    const current = await models()
    if (process.env.PI_MOBILE_CHECK_LIVE_STATE || current.thinking) assert.equal(current.thinking,'high')
  }
  if (process.env.PI_MOBILE_TEST_RENAME) await rename('Read the project file')
  if (process.env.PI_MOBILE_TEST_ATTACHMENT) {
    const bytes = Buffer.alloc(65536, 32)
    bytes.write('PI_NATIVE_FILE_41\n')
    const saved=REMOTE_METHODS['attachment.upload'].result.parse(await client.call('attachment.upload',{
      name:'release notes.txt',mime:'text/plain',data:bytes.toString('base64'),
    }))
    assert.equal(saved.size,bytes.length)
    assert.equal(saved.name,'release notes.txt')
    const fetched=REMOTE_METHODS['attachment.get'].result.parse(await client.call('attachment.get',{path:saved.path}))
    assert.equal(fetched.mime,'text/plain')
    assert.deepEqual(Buffer.from(fetched.data,'base64'),bytes)
    text='Read the attached file.\n"'+saved.path+'"'
  }
  const sent = await client.call('turn.send', {
    sessionKey: key, clientMessageId: 'mobile-resource-0001', mode: 'prompt', text,
  })
  assert.equal(sent.accepted, true)
  if (process.env.PI_MOBILE_TEST_IMAGE_REVIEW) {
    const event = await client.waitFor(e => {
      if (e.m !== 'ui.request') return false
      const req = REMOTE_EVENTS['ui.request'].parse(e.p)
      return req.method === 'custom' && req.kind === 'image_review'
    })
    const req = REMOTE_EVENTS['ui.request'].parse(event.p)
    assert.ok(req.method === 'custom' && req.kind === 'image_review')
    assert.equal(req.image, 'data:image/jpeg;base64,' + readFileSync('e2e/fixtures/background.jpg').toString('base64'))
    assert.equal(req.options[1], 'Adjust colors')
    assert.deepEqual(await client.call('ui.respond',{
      id:req.id,result:{choice:'revise',label:req.options[1],feedback:'Lift the shadows PI_NATIVE_FILE_41'},
    }),{accepted:true})
  }
  if (process.env.PI_MOBILE_TEST_FORM) {
    const seen = new Set<string>()
    const next = async () => {
      const event = await client.waitFor(e => {
        if (e.m !== 'ui.request') return false
        const request = REMOTE_EVENTS['ui.request'].parse(e.p)
        return request.method !== 'notify' && !seen.has(request.id)
      })
      const request = REMOTE_EVENTS['ui.request'].parse(event.p)
      seen.add(request.id)
      return request
    }
    const answer = async (id: string, data: object) => {
      assert.deepEqual(await client.call('ui.respond',{id,...data}),{accepted:true})
    }
    const form = await next()
    if (form.method === 'custom' && form.kind === 'ask_user_question') {
      const answers = [
        {kind:'option', answer:'Preview'},
        {kind:'multi', answer:null, selected:['Unit tests','Build']},
        {kind:'custom', answer:'Friday PI_NATIVE_FILE_41'},
      ].map((a, index) => ({...a, question:form.questions[index].question, questionIndex:index}))
      await answer(form.id,{result:{cancelled:false,answers}})
    } else {
      // The original SDK also supports its sequential select/input adapter.
      assert.ok(form.method === 'select' && form.title.includes('Where should the change land'), JSON.stringify(form))
      await answer(form.id,{value:form.options[0]})
      const checks = await next()
      assert.ok(checks.method === 'input' && checks.title.includes('Which checks should run'))
      await answer(checks.id,{value:'1,2'})
      const timing = await next()
      assert.ok(timing.method === 'select' && timing.title.includes('When should it ship'))
      await answer(timing.id,{value:timing.options.at(-1)})
      const own = await next()
      assert.ok(own.method === 'input' && own.title.includes('When should it ship'))
      await answer(own.id,{value:'Friday PI_NATIVE_FILE_41'})
    }
  }
  if (process.env.PI_MOBILE_TEST_QUESTION) {
    const query = await client.waitFor(e=>e.m==='ui.request' && REMOTE_EVENTS['ui.request'].parse(e.p).method==='confirm')
    const request = REMOTE_EVENTS['ui.request'].parse(query.p)
    assert.equal(request.sessionKey,key)
    assert.deepEqual(await client.call('ui.respond',{id:request.id,confirmed:true}),{accepted:true})
    // The provider verifies the read result after this confirmation, and open() verifies settlement.
    // Dismissal and notices are independently checked by the two-device protocol test.

  }
  const gate = process.env.PI_MOBILE_TEST_QUEUE_GATE
  if (gate) {
    const deadline = Date.now()+8000
    while (!existsSync(gate+'.started') && Date.now()<deadline) await delay(10)
    assert.ok(existsSync(gate+'.started'))
    const messages = ['Keep the format','Optional follow-up','Check the summary']
    for (const [i, message] of messages.entries()) {
      const reply = await client.call('turn.send', {
        sessionKey:key, clientMessageId:'bench-queue-'+i, mode:i===0?'steer':'followUp', text:message,
      })
      assert.equal(reply.accepted,true)
    }
    assert.deepEqual(await client.call('turn.dequeue',{sessionKey:key,index:1}),{restored:[messages[1]]})
    assert.deepEqual(await client.call('turn.dequeue',{sessionKey:key}),{restored:[messages[0],messages[2]]})
    writeFileSync(gate,'done')
  }
  const schema = REMOTE_EVENTS['turn.patch']
  await client.waitFor(e => e.m === 'turn.patch' && schema.parse(e.p).patches.some(
    p => p.op === 'turn.settle' && p.status === 'done'), 30000)
  const snapshot = REMOTE_METHODS['session.open'].result.parse(await open())
  assert.ok(snapshot.turns?.at(-1)?.answer?.includes('Read PI_NATIVE_FILE_41'))
  if (process.env.PI_MOBILE_TEST_REVIEW) {
    assert.deepEqual((await review('turn', {turnId:snapshot.turns!.at(-1)!.id})).files,[])
  }
  if (process.env.PI_MOBILE_TEST_RENAME) {
    const current=await rename('Reviewed the project file')
    assert.deepEqual(current.turns!.map(t=>[t.anchor,t.answer]),snapshot.turns!.map(t=>[t.anchor,t.answer]))
    const entries=readFileSync(key,'utf8').trim().split('\n').map(line=>JSON.parse(line))
    assert.ok(entries.some(e=>e.type==='session_info' && e.name==='Read the project file'))
    assert.ok(entries.some(e=>e.type==='session_info' && e.name==='Reviewed the project file'))
  }
  if (process.env.PI_MOBILE_TEST_FORK) {
    const last = snapshot.turns!.at(-1)!
    const earlier = snapshot.turns!.slice(0,-1)
    assert.ok(earlier.length)
    const bytes = readFileSync(key)
    const reply = REMOTE_METHODS['session.fork'].result.parse(
      await client.call('session.fork', {sessionKey:key, anchor:last.anchor}))
    assert.notEqual(reply.sessionKey,key)
    assert.equal(reply.editorText,text)
    const fork = REMOTE_METHODS['session.open'].result.parse(await client.call('session.open',{sessionKey:reply.sessionKey}))
    assert.deepEqual(fork.turns!.map(t=>[t.anchor,t.answer]),earlier.map(t=>[t.anchor,t.answer]))
    const source = REMOTE_METHODS['session.open'].result.parse(await open())
    assert.equal(source.turns!.at(-1)!.answer,last.answer)
    assert.deepEqual(readFileSync(key),bytes)
  }
  if (process.env.PI_MOBILE_TEST_BRANCH) {
    const last = snapshot.turns!.at(-1)!
    const branches = REMOTE_METHODS['session.branches'].result.parse(await client.call('session.branches',{sessionKey:key}))
    const tip = branches.branches.find(b=>b.current)!
    assert.deepEqual(await client.call('turn.rewind',{sessionKey:key,anchor:last.anchor}),{editorText:text})
    const rewound = REMOTE_METHODS['session.open'].result.parse(await open())
    assert.ok(rewound.turns!.every(t=>t.anchor!==last.anchor))
    assert.deepEqual(await client.call('session.switchBranch',{sessionKey:key,leafId:tip.leafId}),{})
    const restored = REMOTE_METHODS['session.open'].result.parse(await open())
    assert.equal(restored.turns!.at(-1)!.answer,last.answer)
  }
  process.stdout.write('RENDERED\n')
  const end = await input.next()
  assert.equal(end.value, 'DISCONNECT')
  lines.close()
} finally {
  await client.close()
}
