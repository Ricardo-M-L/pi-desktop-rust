// Run with scripts/remote/run-ts.mjs. This uses the original companion reference client.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { createInterface } from 'node:readline'
import { setTimeout as delay } from 'node:timers/promises'
import { decodePairLink, base64UrlDecode, REMOTE_METHODS } from '@shared/remote'
import { generateKeyPair, HandshakeError } from '@shared/remote/crypto'
import { NodeRemoteClient, RemoteRpcError } from '../../src/main/remote/testing/node-client'

const offer = (file: string) => {
  const value = decodePairLink(readFileSync(file, 'utf8'))
  assert.ok(value && value.endpoints.length === 1 && new URL(value.endpoints[0]).hostname === '127.0.0.1')
  return value
}
const current = () => offer(process.env.PI_MOBILE_TEST_LINK!)
const identity = generateKeyPair()
const make = () => new NodeRemoteClient(identity, 'Companion fixture')
let peer = make()
let device = ''
const connect = (client: NodeRemoteClient, token?: string) => {
  const o = current()
  return client.connect(o.endpoints[0], base64UrlDecode(o.hostPub), token)
}
const refused = (err: string) => (e: Error) => e instanceof HandshakeError && e.code === err
async function hello() {
  const value = REMOTE_METHODS['host.hello'].result.parse(await peer.call('host.hello', {
    app: { name: 'Pi Mobile', version: 'fixture', platform: 'android' },
    caps: { templates: [], piUi: [], uiKinds: [] },
  }))
  assert.equal(value.hostId, current().hostId)
  assert.equal(value.deviceId, device)
  assert.equal(value.role, 'operator')
  assert.equal(await peer.ping(), null)
  assert.deepEqual(await peer.call('project.list', {}), { projects: [], allowAllProjects: false })
  assert.deepEqual(await peer.call('session.watchList', {}), { sessions: [] })
  assert.deepEqual(await peer.call('session.unwatchList', {}), {})
  assert.ok(peer.rawFrames.slice(1).every(f => f.binary))
}
const input = createInterface({ input: process.stdin })
for await (const line of input) {
  switch (line) {
    case 'prepare': {
      await assert.rejects(connect(make()), refused('unpaired'))
      const old = offer(process.env.PI_MOBILE_TEST_PREVIOUS!)
      await assert.rejects(connect(make(), old.pairToken), refused('pair_used'))
      const hs = await connect(peer, current().pairToken)
      device = hs.deviceId
      break
    }
    case 'confirm':
      await hello()
      await assert.rejects(connect(new NodeRemoteClient(generateKeyPair()), current().pairToken), refused('pair_used'))
      await assert.rejects(peer.call('session.create', {projectId:'fixture'}),
        e => e instanceof RemoteRpcError && e.err.code === 'not_supported')
      break
    case 'disconnect':
      await peer.close()
      break
    case 'reconnect':
      peer = make()
      assert.equal((await connect(peer)).deviceId, device)
      await hello()
      break
    case 'revoked':
      for (let i = 0; i < 100 && peer.closeCode === null; ++i) await delay(30)
      assert.ok(peer.closeCode !== null)
      await assert.rejects(connect(make()), refused('revoked'))
      break
    case 'forgotten':
      await assert.rejects(connect(make()), refused('unpaired'))
      break
    default:
      throw new Error('Unexpected fixture action')
  }
  console.log('PASS ' + line)
}
await peer.close()
