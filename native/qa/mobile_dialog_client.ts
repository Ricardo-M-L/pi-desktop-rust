import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {createInterface} from 'node:readline'
import {base64UrlDecode,decodePairLink,REMOTE_EVENTS,REMOTE_METHODS} from '@shared/remote'
import {generateKeyPair} from '@shared/remote/crypto'
import {NodeRemoteClient} from '../../src/main/remote/testing/node-client'

const invitation = () => decodePairLink(readFileSync(process.env.PI_MOBILE_TEST_LINK!, 'utf8'))!
const offer = invitation()
const endpoint = new URL(offer.endpoints[0])
endpoint.hostname = '127.0.0.1'
const host = base64UrlDecode(offer.hostPub)
const key = process.env.PI_MOBILE_TEST_SESSION!
const primary = new NodeRemoteClient(generateKeyPair(), 'Dialog operator')
const witnessKey = generateKeyPair()
let witness = new NodeRemoteClient(witnessKey, 'Dialog observer')
const lines = createInterface({input: process.stdin})
const steps = lines[Symbol.asyncIterator]()
async function stage(name: string) {
  console.log('READY '+name)
  assert.equal((await steps.next()).value,name)
}
async function hello(client: NodeRemoteClient) {
  return client.call('host.hello',{app:{name:'Pi Mobile',version:'fixture',platform:'android'},
    caps:{templates:[],piUi:[],uiKinds:['select','confirm','input','editor','notify']}})
}
const open = async (client: NodeRemoteClient) => REMOTE_METHODS['session.open'].result.parse(await client.call('session.open',{sessionKey:key}))
const send = (text:string) => primary.call('turn.send',{sessionKey:key,clientMessageId:'fixture-'+text.slice(1),text,mode:'prompt'})
async function question(client: NodeRemoteClient, method:string, title?:string) {
  const e = await client.waitFor(event => {
    if (event.m !== 'ui.request') return false
    const request = REMOTE_EVENTS['ui.request'].parse(event.p)
    return request.method === method && (!title || ('title' in request && request.title === title))
  },12000)
  return REMOTE_EVENTS['ui.request'].parse(e.p)
}
async function dismissed(client: NodeRemoteClient,id:string,by:string) {
  const e=await client.waitFor(e=>e.m==='ui.dismiss' && REMOTE_EVENTS['ui.dismiss'].parse(e.p).id===id)
  assert.deepEqual(REMOTE_EVENTS['ui.dismiss'].parse(e.p),{id,sessionKey:key,by})
}
try {
  await primary.connect(endpoint.href,host,offer.pairToken)
  assert.equal((await hello(primary)).role,'operator')
  await stage('pair-observer')
  await witness.connect(endpoint.href,host,invitation().pairToken)
  await hello(witness)
  await stage('viewer')
  await open(primary)
  await open(witness)
  const pending = send('/check-plan')
  const select = await question(primary,'select')
  assert.equal((await question(witness,'select')).id, select.id)
  assert.deepEqual((await open(witness)).pendingUi,[select])
  const list = REMOTE_METHODS['session.watchList'].result.parse(await primary.call('session.watchList',{}))
  assert.equal(list.sessions.find(s=>s.sessionKey===key)?.status,'needsInput')
  await assert.rejects(witness.call('ui.respond',{id:select.id,value:'Release'}))
  await witness.close()
  witness = new NodeRemoteClient(witnessKey,'Dialog observer')
  await witness.connect(endpoint.href,host)
  await hello(witness)
  assert.deepEqual((await open(witness)).pendingUi,[select])
  await assert.rejects(primary.call('ui.respond',{id:select.id,confirmed:true}))
  assert.deepEqual(await primary.call('ui.respond',{id:select.id,value:'Preview'}),{accepted:true})
  await dismissed(witness,select.id,'remote')
  assert.deepEqual(await primary.call('ui.cancel',{id:select.id}),{accepted:false})
  const confirm = await question(primary,'confirm')
  assert.deepEqual(await primary.call('ui.respond',{id:confirm.id,confirmed:false}),{accepted:true})
  const input = await question(primary,'input')
  assert.deepEqual(await primary.call('ui.cancel',{id:input.id}),{accepted:true})
  const editor = await question(primary,'editor')
  assert.ok(editor.method==='editor')
  assert.equal(editor.prefill,'Initial draft')
  assert.deepEqual(await primary.call('ui.respond',{id:editor.id,value:'Two\nlines'}),{accepted:true})
  assert.deepEqual(await pending,{accepted:true})
  const notice = await question(primary,'notify')
  assert.ok(notice.method==='notify')
  assert.deepEqual(JSON.parse(notice.message.slice('Reviewed: '.length)),['Preview',false,null,'Two\nlines'])
  const desktop = send('/desktop-plan')
  const local = await question(primary,'confirm','Publish release notes?')
  await stage('desktop-answer')
  await dismissed(primary,local.id,'desktop')
  await dismissed(witness,local.id,'desktop')
  assert.deepEqual(await desktop,{accepted:true})
  await primary.waitFor(event => {
    if (event.m !== 'ui.request') return false
    const notice = REMOTE_EVENTS['ui.request'].parse(event.p)
    return notice.method === 'notify' && notice.message === 'Desktop approved: true'
  })
  const expiry = send('/expire-plan')
  const timed = await question(primary,'confirm','Expiring request')
  assert.equal(timed.timeout,1200)
  await dismissed(primary,timed.id,'system')
  assert.deepEqual(await expiry,{accepted:true})
  assert.deepEqual((await open(primary)).pendingUi,[])
  console.log('PASS encrypted dialogs, same-socket command, viewer, reconnect, first writer and timer')
} finally {
  lines.close()
  await Promise.all([primary.close(),witness.close()])
}
