import assert from 'node:assert/strict'
import { existsSync, readFileSync } from 'node:fs'
import { createInterface } from 'node:readline'
import { setTimeout as delay } from 'node:timers/promises'
import { base64UrlDecode, decodePairLink, REMOTE_EVENTS, REMOTE_METHODS } from '@shared/remote'
import { generateKeyPair } from '@shared/remote/crypto'
import { NodeRemoteClient, RemoteRpcError } from '../../src/main/remote/testing/node-client'

const fixture = JSON.parse(readFileSync(process.env.PI_MOBILE_LIBRARY_FIXTURE!, 'utf8'))
const offer = decodePairLink(readFileSync(process.env.PI_MOBILE_TEST_LINK!, 'utf8'))
assert.ok(offer && new URL(offer.endpoints[0]).hostname === '127.0.0.1')
const keys = generateKeyPair()
const all = new NodeRemoteClient(keys, 'Live library fixture')
const filtered = new NodeRemoteClient(keys, 'Live library fixture')
const publicKey = base64UrlDecode(offer.hostPub)
const hello = {
  app: { name: 'Pi Mobile', version: 'fixture', platform: 'android' },
  caps: { templates: [], piUi: [], uiKinds: [] },
}
await all.connect(offer.endpoints[0], publicKey, offer.pairToken)
await all.call('host.hello', hello)
await filtered.connect(offer.endpoints[0], publicKey)
await filtered.call('host.hello', hello)
const event = REMOTE_EVENTS['sessions.update']
type Update = ReturnType<typeof event.parse>
async function update(client: NodeRemoteClient, match: (v: Update) => boolean) {
  const result = await client.waitFor(e => e.m === 'sessions.update' && match(event.parse(e.p)), 12000)
  return event.parse(result.p)
}
async function quiet(client: NodeRemoteClient) {
  await client.ping()
  await delay(250)
  assert.equal(client.events.filter(e => e.m === 'sessions.update').length, 0)
}
async function watch(client: NodeRemoteClient, projectId?: string) {
  const result = await client.call('session.watchList', projectId ? { projectId } : {})
  return REMOTE_METHODS['session.watchList'].result.parse(result).sessions
}
let timeline = new NodeRemoteClient(keys, 'Timeline viewer')
async function openTimeline(client: NodeRemoteClient, key: string, cursor?: {epoch:string;seq:number}) {
  return REMOTE_METHODS['session.open'].result.parse(await client.call('session.open',{sessionKey:key,...(cursor ? {cursor} : {})}))
}
let cursor: {epoch:string;seq:number}
let reconnect: {epoch:string;seq:number}
async function patch(client: NodeRemoteClient, op: string, includes?: string, sessionKey = created) {
  const parse = REMOTE_EVENTS['turn.patch'].parse
  return parse((await client.waitFor(e => e.m === 'turn.patch' && parse(e.p).sessionKey === sessionKey &&
    parse(e.p).patches.some(p => p.op === op && (!includes || JSON.stringify(p).includes(includes))), 12000)).p)
}
const rename = async (sessionKey: string, title: string) => REMOTE_METHODS['session.rename'].result.parse(
  await all.call('session.rename', {sessionKey, title})).title
let created: string
let isScoped = false
for await (const stage of createInterface({input: process.stdin})) {
  switch (stage) {
    case 'start':
      assert.deepEqual(await watch(all), [])
      break
    case 'main':
      await update(all, p => p.sessions.some(s => s.sessionKey === fixture.mainSession))
      assert.deepEqual((await watch(filtered, fixture.main)).map(s => s.sessionKey).sort(),
        [fixture.mainSession, fixture.aliasSession].sort())
      isScoped = true
      break
    case 'child':
      await update(all, p => p.sessions.some(s => s.sessionKey === fixture.childSession))
      await quiet(filtered)
      await filtered.call('session.unwatchList', {})
      break
    case 'unshared':
      await update(all, p => p.removed?.includes(fixture.mainSession) === true)
      await quiet(filtered)
      break
    case 'restored':
      await update(all, p => p.sessions.some(s => s.sessionKey === fixture.mainSession))
      await quiet(filtered)
      await watch(filtered, fixture.main)
      // The next saved chat must still arrive on the previous authorized filter.
      await assert.rejects(watch(filtered, fixture.private),
        e => e instanceof RemoteRpcError && e.err.code === 'forbidden')
      break
    case 'created': {
      const fresh = (v: Update) => v.sessions.find(s => s.projectId === fixture.main &&
        ![fixture.mainSession, fixture.aliasSession].includes(s.sessionKey) && s.status === 'idle')
      const result = await update(all, p => !!fresh(p))
      created = fresh(result)!.sessionKey
      await timeline.connect(offer.endpoints[0],publicKey)
      await timeline.call('host.hello',hello)
      const snapshot = await openTimeline(timeline,created)
      assert.equal(snapshot.kind,'snapshot')
      assert.equal(snapshot.turns!.length,1)
      assert.equal(snapshot.turns![0].answer,'Mobile watch fixture answer')
      cursor={epoch:snapshot.epoch,seq:snapshot.seq}
      await openTimeline(all,created)
      await update(filtered, p => p.sessions.some(s => s.sessionKey === created))
      break
    }
    case 'running':
    case 'idle':
      for (const peer of [all, filtered])
        await update(peer, p => p.sessions.some(s => s.sessionKey === created && s.status === stage))
      if (stage === 'running') {
        for (const client of [timeline,all]) await patch(client,'text.append','First streamed fragment')
        const mid = await openTimeline(all,created)
        assert.equal(mid.state.running,true)
        assert.equal(mid.turns!.at(-1)!.answer,'First streamed fragment')
        assert.equal(mid.turns!.at(-1)!.user.text,'Wait for the mobile subscription fixture')
        const replay = await openTimeline(timeline,created,cursor)
        assert.equal(replay.kind,'replay')
        assert.ok(replay.patches!.some(p=>p.op==='text.append' && p.delta==='First streamed fragment'))
        assert.deepEqual(replay.patches!.map(p=>p.seq),Array.from({length:replay.seq-cursor.seq},(_,i)=>cursor.seq+1+i))
        reconnect={epoch:replay.epoch,seq:replay.seq}
        await timeline.close()
      }
      if (stage === 'idle') {
        await patch(all,'turn.settle')
        timeline = new NodeRemoteClient(keys,'Reconnected timeline viewer')
        await timeline.connect(offer.endpoints[0],publicKey)
        await timeline.call('host.hello',hello)
        const missed = await openTimeline(timeline,created,reconnect)
        assert.equal(missed.kind,'replay')
        assert.ok(missed.patches!.some(p=>p.op==='turn.settle' && p.status==='done'))
        assert.ok(missed.patches!.some(p=>p.op==='text.append' && p.delta.includes('final fragment')))
        const settled = await openTimeline(timeline,created,{epoch:'expired',seq:0})
        assert.equal(settled.resync,'epoch_changed')
        assert.equal(settled.state.running,false)
        assert.equal(settled.turns!.length,2)
        assert.equal(settled.turns!.at(-1)!.answer,'First streamed fragment and final fragment')
        assert.equal(settled.turns!.at(-1)!.status,'done')
        assert.equal(await rename(created,'Mobile build review'),'Mobile build review')
        await Promise.all([all,filtered].map(peer=>update(peer,p=>p.sessions.some(s=>s.sessionKey===created && s.title==='Mobile build review'))))
        await timeline.call('session.close',{sessionKey:created})
        for (const peer of [all, filtered])
          await update(peer, p => !!p.removed?.includes(fixture.aliasSession))
      }
      break
    case 'tool': {
      await patch(all,'step.upsert','mobile-live-read')
      assert.equal(timeline.events.filter(e=>e.m==='turn.patch' && JSON.stringify(e.p).includes('mobile-live-read')).length,0)
      const open = await openTimeline(timeline,created)
      const t=open.turns!.at(-1)!
      assert.equal(t.status,'running')
      assert.equal(t.steps.find(s=>s.kind==='prose')?.text,'Opening evidence')
      const tool=t.steps.find(s=>s.kind==='tool' && s.toolCallId==='mobile-live-read')
      assert.ok(tool?.kind==='tool' && tool.status==='ok' && tool.node.fields.path==='stream-evidence.txt')
      const detail=REMOTE_METHODS['turn.toolDetail'].result.parse(await timeline.call('turn.toolDetail',{sessionKey:created,toolCallId:'mobile-live-read'}))
      assert.match(detail.output!,/LIVE-BEGIN/)
      assert.match(detail.output!,/LIVE-END/)
      assert.ok(detail.output!.length>detail.node.preview!.length)
      timeline.events.length=0
      break
    }
    case 'withdrawn':
      await timeline.waitFor(e=>e.m==='settings.changed' && REMOTE_EVENTS['settings.changed'].parse(e.p).key==='projects')
      await assert.rejects(openTimeline(timeline,created),e=>e instanceof RemoteRpcError && e.err.code==='forbidden')
      break
    case 'no-late-text':
      await timeline.ping()
      await delay(400)
      assert.ok([timeline,all].every(c=>!c.events.some(e=>JSON.stringify(e.p).includes('PRIVATE-AFTER-WITHDRAWAL'))))
      break
    case 'readonly': {
      assert.equal((await all.call('host.hello',hello) as {role:string}).role,'viewer')
      await assert.rejects(rename(fixture.childSession,'No write access'), e=>e instanceof RemoteRpcError && e.err.code==='forbidden')
      await assert.rejects(all.call('session.create',{projectId:fixture.child}),e=>e instanceof RemoteRpcError && e.err.code==='forbidden')
      for (const [method, params] of [['session.fork', {anchor:'saved'}], ['turn.rewind', {anchor:'saved'}], ['session.switchBranch', {leafId:'saved'}]] as const)
        await assert.rejects(all.call(method,{sessionKey:fixture.childSession,...params}),e=>e instanceof RemoteRpcError && e.err.code==='forbidden')
      await assert.rejects(all.call('turn.dequeue',{sessionKey:fixture.childSession}),e=>e instanceof RemoteRpcError && e.err.code==='forbidden')
      await assert.rejects(all.call('turn.abort',{sessionKey:fixture.childSession}),e=>e instanceof RemoteRpcError && e.err.code==='forbidden')
      await assert.rejects(all.call('turn.send',{sessionKey:fixture.childSession,text:'Denied message',mode:'prompt',clientMessageId:'no-send-001'}),
        e=>e instanceof RemoteRpcError && e.err.code==='forbidden')
      break
    }
    case 'cold-navigation': {
      const key=fixture.mainSession
      const before=await openTimeline(all,key)
      const last=before.turns!.at(-1)!
      const branches=REMOTE_METHODS['session.branches'].result.parse(await all.call('session.branches',{sessionKey:key}))
      const tip=branches.branches.find(b=>b.current)!
      const initial=readFileSync(key)
      const title='Renamed from phone 文件'
      assert.equal(await rename(key, '  '+title+'  '), title)
      await Promise.all([all,filtered].map(peer=>update(peer, p=>p.sessions.some(s=>s.sessionKey===key && s.title===title))))
      assert.equal((await openTimeline(filtered,key)).title,title)
      const renamed=readFileSync(key)
      assert.deepEqual(renamed.subarray(0, initial.length),initial)
      const entry=JSON.parse(renamed.subarray(initial.length).toString())
      assert.equal(entry.type,'session_info')
      assert.equal(entry.parentId,tip.leafId)
      for (const value of ['   ', '😀'.repeat(101)]) {
        await assert.rejects(rename(key,value), e=>e instanceof RemoteRpcError && e.err.code==='bad_request')
      }
      await assert.rejects(rename(fixture.privateSession,title),e=>e instanceof RemoteRpcError && e.err.code==='forbidden')
      const overlays=JSON.parse(readFileSync(fixture.desktopConfig,'utf8')).sessionDisplayNames
      assert.ok(!(key in overlays))
      assert.equal(overlays[fixture.privateSession],'Private display name')
      assert.deepEqual(await all.call('turn.rewind',{sessionKey:key,anchor:last.anchor}),{editorText:last.user.text})
      const after=await openTimeline(all,key)
      assert.notEqual(after.turns!.at(-1)?.anchor,last.anchor)
      assert.deepEqual(await all.call('session.switchBranch',{sessionKey:key,leafId:tip.leafId}),{})
      assert.equal((await openTimeline(all,key)).turns!.at(-1)!.anchor,last.anchor)
      break
    }
    case 'remote-send': {
      assert.equal((await all.call('host.hello',hello) as {role:string}).role,'operator')
      const send={sessionKey:fixture.childSession,text:'Phone background prompt',mode:'prompt',clientMessageId:'phone-send-0001'}
      for (const file of [created,fixture.privateSession,fixture.moved,fixture.link]) {
        await assert.rejects(all.call('turn.send',{...send,sessionKey:file}),e=>e instanceof RemoteRpcError && e.err.code==='forbidden')
      }
      const rs=await Promise.all([all,filtered].map(c=>c.call('turn.send',send).then(v=>REMOTE_METHODS['turn.send'].result.parse(v))))
      assert.equal(rs.filter(v=>v.accepted && !v.duplicate).length,1)
      assert.equal(rs.filter(v=>v.duplicate).length,1)
      for(const [text,mode,id] of [['Phone steering','steer','phone-send-0002'],['Phone follow up','followUp','phone-send-0003']]) {
        assert.deepEqual(await all.call('turn.send',{...send,text,mode,clientMessageId:id}),{accepted:true})
      }
      break
    }
    case 'remote-saved': {
      const response=await openTimeline(all,fixture.childSession)
      const turns=response.turns!.map(t=>t.user.text)
      for(const text of ['Phone background prompt','Phone steering','Phone follow up'])
        assert.equal(turns.filter(q=>q===text).length,1)
      break
    }
    case 'remote-abort': {
      const key=fixture.childSession
      await openTimeline(timeline,key)
      const send=(text:string,mode:string,id:string)=>timeline.call('turn.send',{sessionKey:key,text,mode,clientMessageId:id})
      await send('Hold the response','prompt','abort-run-0001')
      await patch(timeline,'text.append','Holding the response',key)
      assert.equal(await rename(key,'Changed during generation'),'Changed during generation')
      assert.equal((await openTimeline(all,key)).state.running,true)
      assert.equal((await openTimeline(all,key)).title,'Changed during generation')
      await send('Unsent steering','steer','abort-run-0002')
      await send('Unsent follow up','followUp','abort-run-0003')
      for (const [method, params] of [['session.fork',{anchor:'saved'}],['turn.rewind',{anchor:'saved'}],['session.switchBranch',{leafId:'saved'}]] as const)
        await assert.rejects(timeline.call(method,{sessionKey:key,...params}),e=>e instanceof RemoteRpcError && e.err.code==='busy')
      const pull=async (index?:number) => REMOTE_METHODS['turn.dequeue'].result.parse(
        await timeline.call('turn.dequeue',{sessionKey:key,...(index===undefined ? {} : {index})})).restored
      await send('Unsent steering','followUp','dequeue-repeat-01')
      await send('Keep last','followUp','dequeue-last-002')
      assert.deepEqual(await pull(99),[])
      await assert.rejects(timeline.call('turn.dequeue',{sessionKey:fixture.privateSession,index:0}),e=>e instanceof RemoteRpcError && e.err.code==='forbidden')
      assert.deepEqual(await pull(2),['Unsent steering'])
      const live=await openTimeline(timeline,key)
      assert.equal(live.state.running,true)
      assert.deepEqual(live.state.queue,{steering:['Unsent steering'],followUp:['Unsent follow up','Keep last']})
      assert.deepEqual(await pull(0),['Unsent steering'])
      assert.deepEqual(await pull(),['Unsent follow up','Keep last'])
      assert.deepEqual(await pull(),[])
      await send('Unsent steering','steer','dequeue-requeue-01')
      await send('Unsent follow up','followUp','dequeue-requeue-02')
      const stop=REMOTE_METHODS['turn.abort'].result.parse(await timeline.call('turn.abort',{sessionKey:key}))
      assert.deepEqual(stop,{aborted:true,restored:['Unsent steering','Unsent follow up']})
      await patch(timeline,'turn.settle','aborted',key)
      const after=await openTimeline(timeline,key)
      assert.equal(after.state.running,false)
      assert.equal(after.turns!.at(-1)!.status,'aborted')
      break
    }
    case 'remote-create': {
      const host=REMOTE_METHODS['host.hello'].result.parse(await all.call('host.hello',hello))
      assert.ok(host.features.includes('sessionCreate'))
      await assert.rejects(all.call('session.create',{projectId:fixture.private}),e=>e instanceof RemoteRpcError && e.err.code==='forbidden')
      const create=async () => REMOTE_METHODS['session.create'].result.parse(
        await all.call('session.create',{projectId:fixture.child,capabilities:['canvas','unsupported-fixture']})).sessionKey
      const reserved=await create()
      const key=await create()
      assert.notEqual(key,reserved)
      const caps=JSON.parse(readFileSync(fixture.desktopConfig,'utf8')).sessionCapabilities
      assert.deepEqual(caps[key],['canvas'])
      await update(all,p=>p.sessions.some(s=>s.sessionKey===key && s.title==='New session'))
      assert.deepEqual(await all.call('turn.dequeue',{sessionKey:key}),{restored:[]})
      await assert.rejects(all.call('session.switchBranch',{sessionKey:key,leafId:'missing'}),e=>e instanceof RemoteRpcError && e.err.code==='not_found')
      assert.equal(existsSync(key),false)
      assert.deepEqual((await openTimeline(timeline,key)).turns,[])
      const text='Start a separate conversation from the phone'
      await timeline.call('turn.send',{sessionKey:key,text,mode:'prompt',clientMessageId:'first-remote-created'})
      await patch(timeline,'turn.settle','done',key)
      const snapshot=await openTimeline(timeline,key)
      assert.deepEqual(snapshot.turns!.map(t=>[t.user.text,t.answer]),[[text,'Mobile watch fixture answer']])
      const lines=readFileSync(key,'utf8').trim().split('\n').map(line=>JSON.parse(line))
      assert.equal(lines[0].cwd,fixture.child)
      assert.ok(key.endsWith('_'+lines[0].id+'.jsonl'))
      assert.deepEqual(lines.flatMap(r=>r.message && r.message.role!=='system' ? [r.message.role] : []),['user','assistant'])
      const branches=async()=>REMOTE_METHODS['session.branches'].result.parse(await all.call('session.branches',{sessionKey:key})).branches
      const original=(await branches()).find(b=>b.current)!
      assert.ok(original.leafId)
      await openTimeline(all,key)
      await assert.rejects(all.call('turn.rewind',{sessionKey:fixture.privateSession,anchor:'saved'}),e=>e instanceof RemoteRpcError && e.err.code==='forbidden')
      await assert.rejects(all.call('turn.rewind',{sessionKey:key,anchor:'live:pending'}),e=>e instanceof RemoteRpcError && e.err.code==='conflict')
      await assert.rejects(all.call('session.switchBranch',{sessionKey:key,leafId:'missing'}),e=>e instanceof RemoteRpcError && e.err.code==='not_found')
      const anchor=snapshot.turns![0].anchor
      assert.deepEqual(await all.call('turn.rewind',{sessionKey:key,anchor}),{editorText:text})
      await Promise.all([all,timeline].map(client=>patch(client,'timeline.reset',undefined,key)))
      assert.deepEqual((await openTimeline(timeline,key)).turns,[])
      const replay=await openTimeline(all,key,{epoch:snapshot.epoch,seq:snapshot.seq})
      assert.equal(replay.kind,'replay')
      assert.ok(replay.patches!.some(p=>p.op==='timeline.reset'))
      assert.ok((await branches()).some(b=>b.leafId===original.leafId && !b.current))
      all.events.length=0
      timeline.events.length=0
      assert.deepEqual(await all.call('session.switchBranch',{sessionKey:key,leafId:original.leafId}),{})
      await Promise.all([all,timeline].map(client=>patch(client,'timeline.reset',undefined,key)))
      assert.deepEqual((await openTimeline(timeline,key)).turns!.map(t=>[t.user.text,t.answer]),[[text,'Mobile watch fixture answer']])
      assert.equal((await branches()).find(b=>b.current)!.leafId,original.leafId)
      assert.deepEqual(readFileSync(key,'utf8').trim().split('\n').map(line=>JSON.parse(line)),lines)
      // Send an alternative from the rewound root, then return to the untouched initial answer.
      await all.call('turn.rewind',{sessionKey:key,anchor})
      const alternate='Take a different approach from the phone'
      await all.call('turn.send',{sessionKey:key,text:alternate,clientMessageId:'mobile-alternate-turn',mode:'prompt'})
      await patch(all,'turn.settle','done',key)
      const alternateTurns=(await openTimeline(all,key)).turns!
      assert.deepEqual(alternateTurns.map(t=>t.user.text),[alternate])
      const tips=await branches()
      assert.equal(tips.length,2)
      assert.equal(tips.find(b=>b.current)!.title,alternate)
      await all.call('session.switchBranch',{sessionKey:key,leafId:original.leafId})
      assert.deepEqual((await openTimeline(all,key)).turns!.map(t=>t.user.text),[text])
      const fork = async (sessionKey: string, anchor: string) => REMOTE_METHODS['session.fork'].result.parse(
        await all.call('session.fork', {sessionKey, anchor}))
      for (const [file, at, code] of [[reserved, 'u0', 'not_found'], [fixture.privateSession, 'u0', 'forbidden'],
        [fixture.childSession, 'a0', 'not_found'], [fixture.childSession, 'missing', 'not_found'],
        [fixture.childSession, 'live:pending', 'conflict']])
        await assert.rejects(fork(file, at), e => e instanceof RemoteRpcError && e.err.code === code)
      const source = fixture.childSession
      const beforeFork = readFileSync(source)
      const savedTurns = (await openTimeline(timeline, source)).turns!
      const second = savedTurns[1]
      const branch = await fork(source, second.anchor)
      assert.notEqual(branch.sessionKey, source)
      assert.equal(branch.editorText, second.user.text)
      await update(all, p => p.sessions.some(s => s.sessionKey === branch.sessionKey))
      assert.equal(JSON.parse(readFileSync(branch.sessionKey,'utf8').split('\n')[0]).parentSession, source)
      assert.deepEqual((await openTimeline(all, branch.sessionKey)).turns!.map(t => t.anchor), [savedTurns[0].anchor])
      const first = await fork(source, savedTurns[0].anchor)
      assert.equal(first.editorText, savedTurns[0].user.text)
      assert.equal(existsSync(first.sessionKey), false)
      assert.equal(await rename(first.sessionKey,'First draft title'),'First draft title')
      assert.equal(await rename(first.sessionKey,'Second draft title'),'Second draft title')
      assert.equal(existsSync(first.sessionKey),false)
      const draft=await openTimeline(all,first.sessionKey)
      assert.deepEqual(draft.turns,[])
      assert.equal(draft.title,'Second draft title')
      await all.call('turn.send', {sessionKey:first.sessionKey, text:'A new fork response', mode:'prompt', clientMessageId:'send-first-on-fork'})
      await patch(all,'turn.settle','done',first.sessionKey)
      const forkRows = readFileSync(first.sessionKey,'utf8').trim().split('\n').map(line => JSON.parse(line))
      assert.equal(forkRows[0].parentSession, source)
      const draftNames=forkRows.filter(row=>row.type==='session_info' && row.id!=='title')
      assert.deepEqual(draftNames.slice(0,2).map(row=>row.name),['First draft title','Second draft title'])
      assert.equal(draftNames[0].parentId,'title')
      assert.equal(draftNames[1].parentId,draftNames[0].id)
      assert.ok(forkRows.some(row => row.id === 'title'))
      assert.deepEqual((await openTimeline(all,first.sessionKey)).turns!.map(t => t.user.text), ['A new fork response'])
      assert.deepEqual((await openTimeline(timeline,source)).turns!.map(t => t.anchor), savedTurns.map(t => t.anchor))
      assert.deepEqual(readFileSync(source), beforeFork)
      // A second device with no open timeline must still see configuration changes.
      const configured = await create()
      const observer = new NodeRemoteClient(keys, 'Configuration observer')
      await observer.connect(offer.endpoints[0],publicKey)
      await observer.call('host.hello',hello)
      try {
        assert.deepEqual(await all.call('model.set',{sessionKey:configured,modelId:'mock/scripted'}),
          {model:'mock/scripted'})
        await observer.waitFor(e=>{
          if (e.m !== 'settings.changed') return false
          const {key,sessionKey} = REMOTE_EVENTS['settings.changed'].parse(e.p)
          return key === 'models' && sessionKey === configured
        })
        await assert.rejects(all.call('model.set',{sessionKey:configured,modelId:'mock/missing'}))
        assert.deepEqual(await all.call('thinking.set',{sessionKey:configured,level:'high'}),{level:'high'})
        const catalog = REMOTE_METHODS['model.list'].result.parse(await observer.call('model.list',{sessionKey:configured}))
        assert.equal(catalog.current,'mock/scripted')
        assert.equal(catalog.thinking,'off')
        assert.deepEqual(catalog.availableThinking,['off'])
        await openTimeline(all,configured)
        const firstPrompt = 'First prompt after configuring the session'
        await all.call('turn.send',{sessionKey:configured,text:firstPrompt,mode:'prompt',clientMessageId:'configured-first-turn'})
        await patch(all,'turn.settle','done',configured)
        assert.deepEqual((await openTimeline(all,configured)).turns!.map(t=>t.user.text),[firstPrompt])
      } finally {
        await observer.close()
      }
      assert.ok(!existsSync(reserved))
      break
    }
    case 'revoked':
      for (let i = 0; i < 100 && [all, filtered, timeline].some(p => p.closeCode === null); ++i) await delay(30)
      assert.ok([all, filtered, timeline].every(p => p.closeCode !== null))
      break
    default: throw new Error('Unexpected fixture stage')
  }
  for (const client of [all, filtered]) {
    for (const frame of client.events) {
      if (frame.m !== 'sessions.update') continue
      const p = event.parse(frame.p)
      for (const file of [fixture.privateSession, fixture.hiddenSession, fixture.moved, fixture.link, fixture.unindexed]) {
        assert.ok(!p.sessions.some(s => s.sessionKey === file) && !p.removed?.includes(file))
      }
      if (client === filtered && isScoped) {
        assert.ok(p.sessions.every(s => s.projectId === fixture.main))
        assert.ok(!p.removed?.includes(fixture.childSession))
      }
    }
    client.events.length = 0
  }
  console.log('PASS '+stage)
}
await Promise.all([all.close(), filtered.close(), timeline.close()])
