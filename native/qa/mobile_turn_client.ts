import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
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
    caps: { templates: [], piUi: [], uiKinds: [] },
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
  const {value: text, done} = await input.next()
  assert.ok(!done && text)
  if (projectId) {
    key = REMOTE_METHODS['session.create'].result.parse(await client.call('session.create', {projectId})).sessionKey
    assert.deepEqual(REMOTE_METHODS['session.open'].result.parse(await open()).turns, [])
  }
  assert.ok(key)
  const sent = await client.call('turn.send', {
    sessionKey: key, clientMessageId: 'mobile-resource-0001', mode: 'prompt', text,
  })
  assert.equal(sent.accepted, true)
  const schema = REMOTE_EVENTS['turn.patch']
  await client.waitFor(e => e.m === 'turn.patch' && schema.parse(e.p).patches.some(
    p => p.op === 'turn.settle' && p.status === 'done'), 30000)
  const snapshot = REMOTE_METHODS['session.open'].result.parse(await open())
  assert.ok(snapshot.turns?.at(-1)?.answer?.includes('Read PI_NATIVE_FILE_41'))
  process.stdout.write('RENDERED\n')
  const end = await input.next()
  assert.equal(end.value, 'DISCONNECT')
  lines.close()
} finally {
  await client.close()
}
