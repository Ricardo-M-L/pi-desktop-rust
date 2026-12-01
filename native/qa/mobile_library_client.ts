import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { createInterface } from 'node:readline'
import { base64UrlDecode, decodePairLink, REMOTE_METHODS } from '@shared/remote'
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
for await (const stage of createInterface({input:process.stdin})) {
  if (stage === 'none') {
    assert.deepEqual(await projects(),[])
    assert.deepEqual(await list(),[])
    await assert.rejects(open(fixture.mainSession),denied)
    await assert.rejects(list(fixture.hidden),denied)
    await assert.rejects(open(fixture.hiddenSession),denied)
  } else if (stage === 'main') {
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
    assert.deepEqual((await projects()).map(p=>p.id),[fixture.child])
    await assert.rejects(open(fixture.mainSession),denied)
    await assert.rejects(detail(fixture.mainSession,'saved-call'),denied)
    assert.equal((await open(fixture.childSession)).turns![0].user.text,'Child prompt')
  } else throw new Error('Unknown fixture stage')
  console.log('PASS '+stage)
}
await client.close()
