import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { workspaceFsListDir, workspaceFsReadText } from '../../src/main/workspace-fs'
import { parseUnifiedDiff, parsePiDiff } from '../../src/main/remote/diff-model'
import { readFileSync } from 'node:fs'
import { createInterface } from 'node:readline'
import { base64UrlDecode, decodePairLink, REMOTE_EVENTS, REMOTE_METHODS } from '@shared/remote'
import { generateKeyPair } from '@shared/remote/crypto'
import { NodeRemoteClient, RemoteRpcError } from '../../src/main/remote/testing/node-client'

import { mergeCodemodeNestedCalls } from '@shared/tool-call-detail'
import { branchesFromTree } from '../../src/main/remote/branches'
import { flattenTreeFromSessionFile } from '../../src/main/session-tree-from-file'
import { buildRenderNode } from '../../src/main/remote/render-node'
import type { ToolCardDef } from '../../src/extension-compat/adapter-schema'
import type { ToolCallInput } from '../../src/main/remote/render-node'

const fixture = JSON.parse(readFileSync(process.env.PI_MOBILE_LIBRARY_FIXTURE!, 'utf8'))
const offer = decodePairLink(readFileSync(process.env.PI_MOBILE_TEST_LINK!, 'utf8'))
assert.ok(offer && new URL(offer.endpoints[0]).hostname === '127.0.0.1')
const client = new NodeRemoteClient(generateKeyPair(), 'Library fixture')
await client.connect(offer.endpoints[0], base64UrlDecode(offer.hostPub), offer.pairToken)
await client.call('host.hello', {app:{name:'Pi Mobile', platform:'android',version:'qa'},
  caps:{templates:[],piUi:[],uiKinds:[]}})
const denied = (e: Error) => e instanceof RemoteRpcError && e.err.code === 'forbidden'
async function projects() {
  return REMOTE_METHODS['project.list'].result.parse(await client.call('project.list',{})).projects
}
async function open(file: string) {
  return REMOTE_METHODS['session.open'].result.parse(await client.call('session.open',{sessionKey:file}))
}
async function list(projectId?: string) {
  return REMOTE_METHODS['session.watchList'].result.parse(await client.call('session.watchList',projectId?{projectId}:{})).sessions
}
async function detail(file: string, id: string) {
  return REMOTE_METHODS['turn.toolDetail'].result.parse(await client.call('turn.toolDetail', {sessionKey:file, toolCallId:id}))
}
async function review(sessionKey: string, scope: 'git'|'turn', extra: {path?:string,turnId?:string} = {}) {
  return REMOTE_METHODS['review.diff'].result.parse(await client.call('review.diff', {sessionKey,scope,...extra}))
}
async function files(sessionKey: string, path: string, dotfiles = false) {
  const value = await client.call('file.list', {sessionKey, path, dotfiles})
  return REMOTE_METHODS['file.list'].result.parse(value)
}
async function source(sessionKey: string, path: string) {
  return REMOTE_METHODS['file.read'].result.parse(await client.call('file.read', {sessionKey, path}))
}
async function searchFiles(sessionKey: string, query: string) {
  return REMOTE_METHODS['file.search'].result.parse(await client.call('file.search', {sessionKey, query}))
}
async function commands(sessionKey: string) {
  return REMOTE_METHODS['command.list'].result.parse(await client.call('command.list', {sessionKey})).commands
}
async function capabilities(sessionKey: string) {
  return REMOTE_METHODS['capability.list'].result.parse(await client.call('capability.list', {sessionKey})).capabilities
}
async function verifyCapabilities(key: string) {
  const selected = async () => (await capabilities(key)).filter(c => c.enabled).map(c => c.id)
  const set = async (id: string, on: boolean) => REMOTE_METHODS['capability.set'].result.parse(
    await client.call('capability.set',{sessionKey:key,id,on})).enabled
  assert.deepEqual((await capabilities(key)).map(c=>c.id).sort(), ['browser','canvas','chrome','pi-ui'])
  assert.deepEqual(await selected(), [])
  for (const id of ['canvas','pi-ui','canvas']) await set(id, true)
  assert.deepEqual((await selected()).sort(), ['canvas','pi-ui'])
  assert.deepEqual(await set('canvas',false), ['pi-ui'])
  assert.deepEqual((await capabilities(fixture.mainSession)).filter(c=>c.enabled), [])
  await assert.rejects(client.call('capability.set',{sessionKey:key,id:'invalid',on:true}))
  assert.deepEqual(await set('pi-ui',false), [])
  for (const mode of ['off','idle','streaming']) {
    assert.deepEqual(await client.call('settings.cacheWarming.set',{mode}), {mode})
    assert.deepEqual(await client.call('settings.cacheWarming.get',{}), {mode})
  }
  for (const kind of ['capabilities','cacheWarming']) {
    await client.waitFor(event => {
      if (event.m !== 'settings.changed') return false
      const change = REMOTE_EVENTS['settings.changed'].parse(event.p)
      return change.key === kind && change.sessionKey === (kind === 'capabilities' ? key : undefined)
    })
  }
}
async function verifyCommands(sessionKey: string) {
  const rows = await commands(sessionKey)
  assert.deepEqual(rows.find(c => c.name === '/brief'), {
    name:'/brief', description:'Prepare a project brief', category:'prompt',
  })
  assert.deepEqual(rows.find(c => c.name === '/skill:pdf'), {
    name:'/skill:pdf', description:'Check a PDF document', category:'skill',
  })
  assert.ok(rows.some(c => c.name === '/handbook' && c.category === 'extension'))
  assert.equal(new Set(rows.map(c => c.name.toLowerCase())).size, rows.length)
  assert.ok(rows.every(c => (c.description?.length || 0) <= 400))
  await assert.rejects(commands(fixture.privateSession), denied)
}
async function verifyWorkspace(sessionKey: string) {
  for (const [path, dotfiles] of [['.', false], ['src', false], ['.', true]] as const) {
    const upstream = await workspaceFsListDir({workspaceRoot: fixture.main, path, includeDotfiles: dotfiles})
    assert.ok(upstream.ok)
    const expected = upstream.entries.map(e => ({
      path:e.path, name:e.name, dir:e.isDirectory,
      ...(e.size === undefined ? {} : {size:e.size}),
      ...(e.mtimeMs === undefined ? {} : {mtime:Math.round(e.mtimeMs)}),
    }))
    assert.deepEqual(await files(sessionKey, path, dotfiles), {entries:expected, truncated:upstream.truncated})
  }
  const path = 'src/settings.rs'
  const upstream = await workspaceFsReadText({workspaceRoot:fixture.main,path})
  assert.ok(upstream.ok)
  const {ok, ...text} = upstream
  assert.deepEqual(await source(sessionKey, path), {path,...text})
  assert.deepEqual((await searchFiles(sessionKey, 'docs/retry')).entries, [
    {path:'docs/retry-policy.md',name:'retry-policy.md',dir:false},
  ])
  await assert.rejects(source(sessionKey, '../expected.json'), denied)
  await assert.rejects(files(sessionKey, '../'), missing)
  await assert.rejects(source(sessionKey, 'src'), missing)
}
const missing = (e: Error) => e instanceof RemoteRpcError && e.err.code === 'not_found'
const attachment = {name:'release notes.md',mime:'text/markdown',data:Buffer.from('附件 · release').toString('base64')}
let attachmentPath: string
for await (const stage of createInterface({input:process.stdin})) {
  if (stage === 'none') {
    await assert.rejects(capabilities(fixture.mainSession),denied)
    await assert.rejects(client.call('capability.set',{sessionKey:fixture.mainSession,id:'pi-ui',on:true}),denied)
    await assert.rejects(commands(fixture.mainSession),denied)
    await assert.rejects(client.call('model.list',{sessionKey:fixture.mainSession}),denied)
    await assert.rejects(client.call('model.set',{sessionKey:fixture.mainSession,modelId:'mock/scripted'}),denied)
    await assert.rejects(files(fixture.mainSession,'.'),denied)
    await assert.rejects(source(fixture.mainSession,'evidence.txt'),denied)
    await assert.rejects(searchFiles(fixture.mainSession,'evidence'),denied)
    await assert.rejects(review(fixture.mainSession,"git"),denied)
    assert.deepEqual(await projects(),[])
    assert.deepEqual(await list(),[])
    await assert.rejects(open(fixture.mainSession),denied)
    await assert.rejects(list(fixture.hidden),denied)
    await assert.rejects(open(fixture.hiddenSession),denied)
  } else if (stage === 'main') {
    const saved = REMOTE_METHODS['attachment.upload'].result.parse(await client.call('attachment.upload',attachment))
    attachmentPath = saved.path
    assert.equal(saved.name,attachment.name)
    assert.equal(saved.size,Buffer.byteLength('附件 · release'))
    await verifyCapabilities(fixture.aliasSession)
    await verifyCommands(fixture.aliasSession)
    await verifyWorkspace(fixture.aliasSession)
    const roots=await projects()
    assert.equal(roots.length,1)
    assert.equal(roots[0].id,fixture.main)
    assert.equal(roots[0].branch,'main')
    const sessions=await list(fixture.main)
    assert.deepEqual(sessions.map(s=>s.sessionKey).sort(),[fixture.mainSession,fixture.aliasSession].sort())
    assert.equal((await open(fixture.aliasSession)).turns![0].answer,"CLI-SAVED-ANSWER")
    const tree = await flattenTreeFromSessionFile(fixture.mainSession, fixture.main)
    const branches = REMOTE_METHODS['session.branches'].result.parse(await client.call('session.branches', {sessionKey:fixture.mainSession})).branches
    assert.deepEqual(branches, branchesFromTree(tree.nodes, tree.leafId))
    assert.equal(branches[0].turns, 25)
    assert.ok(branches.some(b => !b.current))
    await assert.rejects(client.call('session.branches', {sessionKey:fixture.privateSession}),denied)
    const snapshot=await open(fixture.mainSession)
    assert.equal(snapshot.kind,'snapshot')
    assert.equal(snapshot.hasOlder,true)
    assert.deepEqual(snapshot.turns!.map(t=>t.anchor),Array.from({length:20},(_,i)=>'u'+(i+5)))
    const turn=snapshot.turns!.at(-1)!
    assert.equal(turn.activity.counts.read,1)
    assert.equal(turn.steps.find(s=>s.kind==='tool')?.node.preview,'SAVED-TOOL-RESULT')
    assert.equal(turn.answer,'SAVED-FINAL-ANSWER')
    assert.equal(snapshot.title,'Allowed history')
    const projected = snapshot.turns!.find(t => t.anchor === 'u20')!
    const changes = await review(fixture.mainSession, 'git')
    assert.equal(changes.branch, 'main')
    assert.equal(changes.file, undefined)
    assert.ok(changes.files.some(f => f.path === 'docs/retry-policy.md' && f.add === 3 && f.status === 'added'))
    const tracked = parseUnifiedDiff(execFileSync('git',['-C',fixture.main,'diff','HEAD','--','src/settings.rs'],{encoding:'utf8'}))[0]
    assert.deepEqual((await review(fixture.mainSession,'git',{path:tracked.path})).file,
      {path:tracked.path,lines:tracked.lines,truncated:false})
    const sessionTurns = await review(fixture.mainSession,'turn',{turnId:projected.id})
    assert.deepEqual(sessionTurns.files.map(f=>f.path),['a.txt','z.txt','w.txt'])
    for (const step of projected.steps) {
      if (step.kind !== 'tool' || !['edit','write'].includes(step.node.template)) continue
      const preview = step.node.preview ?? ''
      const lines = step.node.template === 'edit' ? parsePiDiff(preview) :
        preview.split('\n').map((s,i)=>({k:'add',n:i+1,s}))
      const result = await review(fixture.mainSession,'turn',{turnId:projected.id,path:String(step.node.fields.path)})
      assert.deepEqual(result.file?.lines,[...lines,...(step.node.detail ? [{k:'gap',s:'…'}] : [])])
    }
    assert.deepEqual((await review(fixture.mainSession,'turn',{turnId:'t-u0'})).files,[])
    assert.deepEqual((await review(fixture.mainSession,'turn')).files,[])
    await assert.rejects(review(fixture.mainSession,'turn',{turnId:'missing'}),missing)
    await assert.rejects(review(fixture.mainSession,'git',{path:'unmodified.md'}),missing)
    await assert.rejects(review(fixture.privateSession,'git'),denied)
    for (const input of fixture.cases as (ToolCallInput & {id:string,card?:ToolCardDef,nestedCalls?:unknown})[]) {
      const expected = buildRenderNode({...input, details:mergeCodemodeNestedCalls(input.details,input.nestedCalls), phase:'end'}, input.card)
      const item = projected.steps.find(step => step.kind === 'tool' && step.toolCallId === input.id)
      assert.ok(item?.kind === 'tool', input.id)
      assert.deepEqual(item.node, expected, input.id+' snapshot')
      assert.deepEqual(await detail(fixture.mainSession,input.id), {
        node: expected, ...(expected.preview ? {output:expected.preview} : {}),
      }, input.id+' detail')
    }
    assert.equal((await detail(fixture.mainSession,'archived-call')).output, 'EARLY')
    for (const id of ['hidden-call','unknown-id']) {
      await assert.rejects(detail(fixture.mainSession,id), (e: Error) => e instanceof RemoteRpcError && e.err.code === 'not_found')
    }
    const page=REMOTE_METHODS['turn.page'].result.parse(await client.call('turn.page',{sessionKey:fixture.mainSession,before:'u5',limit:3}))
    assert.deepEqual(page.turns.map(t=>t.anchor),['u2','u3','u4'])
    assert.equal(page.hasOlder,true)
    for(const file of [fixture.childSession,fixture.privateSession,fixture.moved,fixture.link,fixture.unindexed]) {
      await assert.rejects(open(file),denied)
      await assert.rejects(detail(file,'saved-call'),denied)
    }
    await assert.rejects(list(fixture.child),denied)
    await assert.rejects(list(fixture.private),denied)
  } else if(stage==='viewer-review') {
    assert.deepEqual(await client.call('attachment.get',{path:attachmentPath}), {mime:attachment.mime,data:attachment.data})
    await assert.rejects(client.call('attachment.upload',attachment),denied)
    await assert.rejects(client.call('attachment.get',{path:fixture.desktopConfig}),missing)
    assert.ok((await capabilities(fixture.aliasSession)).some(c=>c.id==='pi-ui' && c.available))
    assert.deepEqual(await client.call('settings.cacheWarming.get',{}), {mode:'streaming'})
    await assert.rejects(client.call('capability.set',{sessionKey:fixture.aliasSession,id:'canvas',on:true}),denied)
    await assert.rejects(client.call('settings.cacheWarming.set',{mode:'idle'}),denied)
    const key=fixture.mainSession
    const choices=REMOTE_METHODS['model.list'].result.parse(await client.call('model.list',{sessionKey:key}))
    assert.ok(choices.models.some(m=>m.id==='mock/scripted' && m.group==='custom'))
    await assert.rejects(client.call('model.set',{sessionKey:key,modelId:'mock/scripted'}),denied)
    await assert.rejects(client.call('thinking.set',{sessionKey:key,level:'off'}),denied)
    await verifyCommands(fixture.mainSession)
    await verifyWorkspace(fixture.mainSession)
    assert.ok((await review(fixture.mainSession,'git',{path:'src/settings.rs'})).file?.lines.length)
    assert.ok((await review(fixture.mainSession,'turn',{turnId:'t-u20',path:'a.txt'})).file?.lines.length)
  } else if(stage==='refresh') {
    assert.deepEqual((await list(fixture.main)).map(s=>s.sessionKey),[fixture.mainSession])
    await assert.rejects(open(fixture.aliasSession),denied)
  } else if(stage==='two') {
    const roots=await projects()
    assert.equal(roots.length,2)
    const child=roots.find(p=>p.id===fixture.child)!
    assert.equal(child.branch,'mobile-child')
    assert.equal(child.repo,fixture.main)
    assert.equal((await list(fixture.child))[0].sessionKey,fixture.childSession)
    assert.equal((await open(fixture.childSession)).turns![0].answer,'CHILD-ANSWER')
    assert.equal((await list()).length,2)
  } else if(stage==='child') {
    await assert.rejects(review(fixture.mainSession,'git'),denied)
    assert.deepEqual((await review(fixture.childSession,'git')).files,[])
    assert.deepEqual((await projects()).map(p=>p.id),[fixture.child])
    await assert.rejects(open(fixture.mainSession),denied)
    await assert.rejects(detail(fixture.mainSession,'saved-call'),denied)
    assert.equal((await open(fixture.childSession)).turns![0].user.text,'Child prompt')
  } else throw new Error('Unknown fixture stage')
  console.log('PASS '+stage)
}
await client.close()
