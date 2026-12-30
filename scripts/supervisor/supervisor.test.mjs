import { describe, it } from 'node:test';
import assert from 'node:assert/strict';
import {
    Supervisor,
    ProviderHandle,
    SupervisionResult,
    DEFAULT_MAX_RETRIES,
    RETRY_BASE_MS,
} from './supervisor.mjs';
import { ProviderFailure, fccRouting } from './providers.mjs';

// ---------------------------------------------------------------------------
// Mock provider: minimal object that satisfies the supervisor's provider
// interface (probe() -> { model, quota }, work(model, prompt) -> patch).
// ---------------------------------------------------------------------------

function makeMockProvider({ id, shouldFailProbe = false, shouldFailWork = false,
    probeResult = { model: 'kilo/kilo-auto/free', quota: 'unlimited' },
    workResult = '// generated patch', probeError, workError }) {
    return {
        id,
        async probe() {
            if (shouldFailProbe) throw probeError || new ProviderFailure(`probe failed for ${id}`, 0);
            return probeResult;
        },
        async work(model, prompt) {
            if (shouldFailWork) throw workError || new ProviderFailure(`work failed for ${id}`, 0);
            return workResult;
        },
    };
}

function makeFailingMockProvider({ id, failOnWorkAfter = 1, failError }) {
    let workCalls = 0;
    return {
        id,
        async probe() {
            return { model: 'open_router/openrouter/free', quota: 'available' };
        },
        async work(model, prompt) {
            workCalls += 1;
            if (workCalls <= failOnWorkAfter) {
                throw failError || new ProviderFailure(`transient failure ${id}`, 0);
            }
            return `// success after ${workCalls} attempts`;
        },
    };
}

async function supervisorWithMocks(handles) {
    const sup = new Supervisor({ stateDir: '.wolfos-supervisor-test' });
    for (const { id, provider, type } of handles) {
        sup.register({ id, type: type || 'cli', provider });
    }
    return sup;
}

function isFreeLike(model) {
    return model === 'kilo/kilo-auto/free' || model === 'open_router/openrouter/free' || /:free$/i.test(model);
}

describe('ProviderHandle', () => {
    it('is selectable when available and not in retry backoff', () => {
        const h = new ProviderHandle('x', {}, 'cli');
        h.available = true;
        h.retryAt = 0;
        assert.ok(h.isSelectable());
    });

    it('is not selectable when unavailable', () => {
        const h = new ProviderHandle('x', {}, 'cli');
        h.available = false;
        assert.ok(!h.isSelectable());
    });

    it('is not selectable while in retry backoff', () => {
        const h = new ProviderHandle('x', {}, 'cli');
        h.available = true;
        h.retryAt = Date.now() + 60_000;
        assert.ok(!h.isSelectable());
    });

    it('is selectable after retryAt passes', () => {
        const h = new ProviderHandle('x', {}, 'cli');
        h.available = true;
        h.retryAt = Date.now() - 1;
        assert.ok(h.isSelectable());
    });
});

describe('SupervisionResult', () => {
    it('records execution metadata', () => {
        const r = new SupervisionResult({ taskId: 't1', providerId: 'fcc', model: 'm1',
            patched: '// p', attempts: 2, durationMs: 50 });
        assert.equal(r.taskId, 't1');
        assert.equal(r.providerId, 'fcc');
        assert.equal(r.model, 'm1');
        assert.equal(r.patched, '// p');
        assert.equal(r.attempts, 2);
        assert.equal(r.durationMs, 50);
        assert.ok(typeof r.timestamp === 'number');
    });
});

describe('Supervisor registration', () => {
    it('registers and lists providers', () => {
        const sup = new Supervisor();
        sup.register({ id: 'a', type: 'cli', provider: makeMockProvider({ id: 'a' }) });
        sup.register({ id: 'b', type: 'fcc', provider: makeMockProvider({ id: 'b' }) });
        assert.deepEqual(sup.listProviderIds().sort(), ['a', 'b']);
        assert.ok(sup.hasProvider('a'));
        assert.ok(!sup.hasProvider('zzz'));
    });

    it('rejects duplicate registration', () => {
        const sup = new Supervisor();
        sup.register({ id: 'a', type: 'cli', provider: makeMockProvider({ id: 'a' }) });
        assert.throws(() => sup.register({ id: 'a', type: 'cli', provider: makeMockProvider({ id: 'a' }) }),
            /already registered/);
    });

    it('rejects config without id', () => {
        const sup = new Supervisor();
        assert.throws(() => sup.register({ type: 'cli', provider: {} }), /requires a string id/);
    });

    it('rejects FCC config without url/version when no provider supplied', () => {
        const sup = new Supervisor();
        assert.throws(() => sup.register({ id: 'fcc', type: 'fcc' }),
            /requires url and version/);
    });

    it('accepts an FCC config with a pre-built provider and no url/version', () => {
        const sup = new Supervisor();
        sup.register({ id: 'fcc', type: 'fcc', provider: makeMockProvider({ id: 'fcc' }) });
        assert.ok(sup.hasProvider('fcc'));
    });
});

describe('Supervisor probe', () => {
    it('marks a provider available on successful probe', async () => {
        const sup = await supervisorWithMocks([{ id: 'ok', provider: makeMockProvider({ id: 'ok' }), type: 'cli' }]);
        const result = await sup.probe('ok');
        assert.ok(result.ok);
        assert.equal(result.model, 'kilo/kilo-auto/free');
        assert.ok(sup.getHandle('ok').available);
        assert.equal(sup.getHandle('ok').failures, 0);
    });

    it('records failure without throwing on probe error', async () => {
        const sup = await supervisorWithMocks([{ id: 'bad', provider: makeMockProvider({ id: 'bad', shouldFailProbe: true }), type: 'cli' }]);
        const result = await sup.probe('bad');
        assert.ok(!result.ok);
        assert.ok(sup.getHandle('bad').failures >= 1);
        assert.ok(sup.getHandle('bad').lastError);
    });

    it('probeAll probes every provider and isolates failures', async () => {
        const sup = await supervisorWithMocks([
            { id: 'ok', provider: makeMockProvider({ id: 'ok' }), type: 'cli' },
            { id: 'bad', provider: makeMockProvider({ id: 'bad', shouldFailProbe: true }), type: 'cli' },
        ]);
        const results = await sup.probeAll();
        assert.equal(results.length, 2);
        const byId = Object.fromEntries(results.map((r) => [r.id, r]));
        assert.ok(byId.ok.ok);
        assert.ok(!byId.bad.ok);
    });

    it('availableProviders returns only selectable providers', async () => {
        const sup = await supervisorWithMocks([
            { id: 'ok', provider: makeMockProvider({ id: 'ok' }), type: 'cli' },
            { id: 'bad', provider: makeMockProvider({ id: 'bad', shouldFailProbe: true }), type: 'cli' },
        ]);
        await sup.probeAll();
        const avail = sup.availableProviders();
        assert.equal(avail.length, 1);
        assert.equal(avail[0].id, 'ok');
    });
});

describe('Supervisor provider selection', () => {
    it('selects a specific provider when requested', async () => {
        const sup = await supervisorWithMocks([{ id: 'a', provider: makeMockProvider({ id: 'a' }), type: 'cli' }]);
        await sup.probe('a');
        const h = sup.selectProvider({ providerId: 'a' });
        assert.equal(h.id, 'a');
    });

    it('throws when the requested provider is not selectable', async () => {
        const sup = await supervisorWithMocks([{ id: 'a', provider: makeMockProvider({ id: 'a', shouldFailProbe: true }), type: 'cli' }]);
        await sup.probe('a');
        assert.throws(() => sup.selectProvider({ providerId: 'a' }), /not selectable/);
    });

    it('prefers FCC by default', async () => {
        const sup = await supervisorWithMocks([
            { id: 'cli1', provider: makeMockProvider({ id: 'cli1' }), type: 'cli' },
            { id: 'fcc1', provider: makeMockProvider({ id: 'fcc1' }), type: 'fcc' },
        ]);
        await sup.probeAll();
        const h = sup.selectProvider({});
        assert.equal(h.type, 'fcc');
    });

    it('filters by type when requested', async () => {
        const sup = await supervisorWithMocks([
            { id: 'c1', provider: makeMockProvider({ id: 'c1' }), type: 'cli' },
            { id: 'c2', provider: makeMockProvider({ id: 'c2' }), type: 'cli' },
        ]);
        await sup.probeAll();
        assert.equal(sup.selectProvider({ type: 'cli' }).type, 'cli');
        assert.throws(() => sup.selectProvider({ type: 'fcc' }), /No FCC provider/);
    });

    it('prefers a requested model among candidates', async () => {
        const sup = await supervisorWithMocks([
            { id: 'm1', provider: makeMockProvider({ id: 'm1', probeResult: { model: 'kilo/a/free', quota: 'unlimited' } }), type: 'cli' },
            { id: 'm2', provider: makeMockProvider({ id: 'm2', probeResult: { model: 'kilo/b/free', quota: 'unlimited' } }), type: 'cli' },
        ]);
        await sup.probeAll();
        const h = sup.selectProvider({ model: 'kilo/b/free' });
        assert.equal(h.id, 'm2');
    });

    it('throws when no provider is available', () => {
        const sup = new Supervisor();
        assert.throws(() => sup.selectProvider({}), /No provider is available/);
    });
});

describe('Supervisor execute', () => {
    it('executes a task successfully through an available provider', async () => {
        const sup = await supervisorWithMocks([
            { id: 'p1', provider: makeMockProvider({ id: 'p1' }), type: 'cli' },
        ]);
        await sup.probeAll();
        const result = await sup.execute('t1', 'do something');
        assert.ok(result.patched);
        assert.equal(result.providerId, 'p1');
        assert.equal(result.attempts, 1);
        assert.equal(sup.completed.get('t1').taskId, 't1');
    });

    it('retries on transient failure and succeeds', async () => {
        const sup = await supervisorWithMocks([
            { id: 'p1', provider: makeFailingMockProvider({ id: 'p1', failOnWorkAfter: 1 }), type: 'cli' },
        ]);
        await sup.probeAll();
        const result = await sup.execute('t2', 'retry me', { maxRetries: 3 });
        assert.equal(result.patched, '// success after 2 attempts');
        assert.equal(result.attempts, 2);
    });

    it('fails after maxRetries when work always fails', async () => {
        const sup = await supervisorWithMocks([
            { id: 'p1', provider: makeFailingMockProvider({ id: 'p1', failOnWorkAfter: 99 }), type: 'cli' },
        ]);
        await sup.probeAll();
        await assert.rejects(() => sup.execute('t3', 'always fail', { maxRetries: 2 }),
            /failed after 2 attempts/);
    });

    it('enforces maxRetries via constructor default', async () => {
        const sup = await supervisorWithMocks([
            { id: 'p1', provider: makeFailingMockProvider({ id: 'p1', failOnWorkAfter: 99 }), type: 'cli' },
        ]);
        await sup.probeAll();
        await assert.rejects(() => sup.execute('t4', 'fail'), /failed after 3 attempts/);
    });

    it('rejects empty taskId and prompt', async () => {
        const sup = await supervisorWithMocks([{ id: 'p1', provider: makeMockProvider({ id: 'p1' }), type: 'cli' }]);
        await assert.rejects(() => sup.execute('', 'prompt'), /non-empty taskId/);
        await assert.rejects(() => sup.execute('t', ''), /non-empty prompt/);
    });

    it('surfaces mandatory-review failures immediately without retrying', async () => {
        const sup = await supervisorWithMocks([
            { id: 'p1', provider: makeMockProvider({
                id: 'p1',
                shouldFailWork: true,
                workError: new ProviderFailure('requires human approval', 0),
            }), type: 'cli' },
        ]);
        await sup.probeAll();
        await assert.rejects(() => sup.execute('t5', 'needs review', { maxRetries: 3 }),
            /requires human approval/);
    });

    it('respects autoContinue disabled', async () => {
        const sup = await supervisorWithMocks([{ id: 'p1', provider: makeMockProvider({ id: 'p1' }), type: 'cli' }]);
        sup.disableAutoContinue();
        await assert.rejects(() => sup.execute('t6', 'x'), /auto-continue is disabled/);
        sup.enableAutoContinue();
        await sup.probeAll();
        const result = await sup.execute('t6', 'x');
        assert.ok(result);
    });
});

describe('Supervisor runBatch', () => {
    it('runs multiple tasks and stops on mandatory review', async () => {
        const p2 = makeMockProvider({ id: 'p2', shouldFailWork: true,
            workError: new ProviderFailure('requires human approval', 0) });
        const sup = await supervisorWithMocks([
            { id: 'p1', provider: makeMockProvider({ id: 'p1' }), type: 'cli' },
            { id: 'p2', provider: p2, type: 'cli' },
        ]);
        await sup.probeAll();
        const results = await sup.runBatch([
            { taskId: 'b1', prompt: 'first', providerId: 'p1' },
            { taskId: 'b2', prompt: 'second', providerId: 'p2' },
        ]);
        assert.equal(results.length, 2);
        assert.ok(results[0].ok);
        assert.ok(!results[1].ok);
        assert.ok(results[1].error.includes('requires human approval'));
    });
});

describe('Supervisor status', () => {
    it('reports provider and task status', async () => {
        const sup = await supervisorWithMocks([
            { id: 'p1', provider: makeMockProvider({ id: 'p1' }), type: 'cli' },
        ]);
        await sup.probeAll();
        await sup.execute('t1', 'do it');
        const status = sup.getStatus();
        assert.equal(status.providers.length, 1);
        assert.ok(status.providers[0].selectable);
        assert.equal(status.completed, 1);
        assert.equal(status.autoContinue, true);
    });
});

describe('providers.mjs routing helpers', () => {
    it('fccRouting returns only free routes', () => {
        const config = { fields: [
            { key: 'MODEL', value: 'kilo/kilo-auto/free' },
            { key: 'MODEL_FALLBACKS', value: JSON.stringify([{ model: 'open_router/openrouter/free' }]) },
        ] };
        const catalog = { models: ['kilo/kilo-auto/free', 'open_router/openrouter/free'] };
        const models = fccRouting(config, catalog);
        assert.ok(models.includes('kilo/kilo-auto/free'));
        assert.ok(models.every(isFreeLike));
    });

    it('fccRouting throws when a route is not free', () => {
        const config = { fields: [
            { key: 'MODEL', value: 'kilo/kilo-auto/free' },
            { key: 'MODEL_FALLBACKS', value: JSON.stringify([{ model: 'kilo/paid-model/paid' }]) },
        ] };
        const catalog = { models: ['kilo/kilo-auto/free', 'kilo/paid-model/paid'] };
        assert.throws(() => fccRouting(config, catalog), /without a verified free route/);
    });
});

describe('DEFAULT constants', () => {
    it('exports expected defaults', () => {
        assert.equal(DEFAULT_MAX_RETRIES, 3);
        assert.equal(RETRY_BASE_MS, 1_000);
    });
});
