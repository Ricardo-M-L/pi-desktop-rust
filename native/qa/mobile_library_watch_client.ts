import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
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
      await update(filtered, p => p.sessions.some(s => s.sessionKey === created))
      break
    }
    case 'running':
    case 'idle':
      for (const peer of [all, filtered])
        await update(peer, p => p.sessions.some(s => s.sessionKey === created && s.status === stage))
      if (stage === 'idle') {
        for (const peer of [all, filtered])
          await update(peer, p => !!p.removed?.includes(fixture.aliasSession))
      }
      break
    case 'revoked':
      for (let i = 0; i < 100 && [all, filtered].some(p => p.closeCode === null); ++i) await delay(30)
      assert.ok([all, filtered].every(p => p.closeCode !== null))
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
await Promise.all([all.close(), filtered.close()])
