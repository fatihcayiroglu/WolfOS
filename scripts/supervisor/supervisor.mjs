import {
    ProviderFailure,
    FccProvider,
    CliProvider,
    recheckMs,
} from './providers.mjs';

const DEFAULT_MAX_RETRIES = 3;
const RETRY_BASE_MS = 1_000;

// ---------------------------------------------------------------------------
// Provider handle: runtime state tracked by the supervisor for one adapter.
// ---------------------------------------------------------------------------

export class ProviderHandle {
    constructor(id, provider, type) {
        this.id = id;
        this.provider = provider;
        this.type = type; // 'fcc' | 'cli'
        this.available = false;
        this.model = null;
        this.quota = null;
        this.failures = 0;
        this.retryAt = 0;
        this.lastProbeAt = 0;
        this.lastError = null;
    }

    // True when the provider may be selected for new work right now.
    isSelectable(now = Date.now()) {
        return this.available && (!this.retryAt || now >= this.retryAt);
    }
}

// ---------------------------------------------------------------------------
// Result of one supervised execution.
// ---------------------------------------------------------------------------

export class SupervisionResult {
    constructor({ taskId, providerId, model, patched, attempts, durationMs }) {
        this.taskId = taskId;
        this.providerId = providerId;
        this.model = model;
        this.patched = patched;
        this.attempts = attempts;
        this.durationMs = durationMs;
        this.timestamp = Date.now();
    }
}

// ---------------------------------------------------------------------------
// Autonomous multi-agent supervisor.
//
// Routes work across FCC and local CLI adapters (codex, copilot-student,
// opencode, evren), probing each provider for verified free routes and
// enforced zero-additional-charge quotas before execution. Failures are
// isolated per provider; a single unhealthy adapter never blocks the others.
// Mandatory reviews (approval_required) are surfaced as ProviderFailure so the
// supervisor never auto-executes work requiring human approval.
// ---------------------------------------------------------------------------

export class Supervisor {
    constructor({ providers = [], stateDir = '.wolfos-supervisor', maxRetries = DEFAULT_MAX_RETRIES } = {}) {
        this.stateDir = stateDir;
        this.maxRetries = Math.max(1, Number(maxRetries) || DEFAULT_MAX_RETRIES);
        this.handles = new Map();   // id -> ProviderHandle
        this.completed = new Map(); // taskId -> SupervisionResult
        this.running = false;
        this._autoContinue = true;

        for (const config of providers) {
            this.register(config);
        }
    }

    // Register a provider. FCC configs need { type: 'fcc', id, url, version }.
    // CLI configs need { id, executable, args } (a CliProvider-compatible config).
    register(config) {
        const id = config.id;
        if (!id || typeof id !== 'string') {
            throw new Error('Provider config requires a string id');
        }
        if (this.handles.has(id)) {
            throw new Error(`Provider already registered: ${id}`);
        }

        let provider;
        if (config.provider) {
            // Caller-supplied provider object (e.g. a test double).
            provider = config.provider;
        } else if (config.type === 'fcc') {
            if (!config.url || !config.version) {
                throw new Error(`FCC provider ${id} requires url and version`);
            }
            provider = new FccProvider(config.url, config.version);
        } else {
            provider = new CliProvider(config);
        }

        const handle = new ProviderHandle(id, provider, config.type || 'cli');
        this.handles.set(id, handle);
        return handle;
    }

    unregister(id) {
        this.handles.delete(id);
    }

    getHandle(id) {
        return this.handles.get(id);
    }

    listProviderIds() {
        return [...this.handles.keys()];
    }

    hasProvider(id) {
        return this.handles.has(id);
    }

    // Probe one provider. Results are recorded on the handle; failures are
    // isolated and returned (not thrown) so one bad adapter cannot abort a
    // full probe sweep.
    async probe(id) {
        const handle = this.handles.get(id);
        if (!handle) throw new Error(`Unknown provider: ${id}`);
        const now = Date.now();

        try {
            const info = await handle.provider.probe();
            handle.available = true;
            handle.model = info.model;
            handle.quota = info.quota;
            handle.failures = 0;
            handle.retryAt = 0;
            handle.lastError = null;
            handle.lastProbeAt = now;
            return { id, ok: true, model: info.model, quota: info.quota, type: handle.type };
        } catch (error) {
            handle.available = false;
            handle.failures += 1;
            handle.lastError = error instanceof ProviderFailure ? error.message : String(error);
            handle.retryAt =
                error instanceof ProviderFailure && Number.isFinite(error.retryAt) && error.retryAt > 0
                    ? error.retryAt
                    : now + RETRY_BASE_MS;
            handle.lastProbeAt = now;
            return {
                id,
                ok: false,
                error: handle.lastError,
                retryAt: handle.retryAt,
                type: handle.type,
            };
        }
    }

    // Probe every registered provider concurrently. Individual failures never
    // reject the sweep.
    async probeAll() {
        const results = await Promise.allSettled(
            [...this.handles.keys()].map((id) => this.probe(id))
        );
        return results.map((result) =>
            result.status === 'fulfilled'
                ? result.value
                : { id: 'unknown', ok: false, error: String(result.reason), type: 'unknown' }
        );
    }

    // Providers that are currently available and not in retry backoff.
    availableProviders(now = Date.now()) {
        return [...this.handles.values()].filter((h) => h.isSelectable(now));
    }

    // Select the best provider for a task.
    //
    // Preferences:
    //   providerId  - use a specific provider (must be selectable)
    //   type        - 'fcc' or 'cli'
    //   model       - prefer a specific model among candidates
    //   adapterName - match a CliProvider config id
    //
    // Default order: FCC first (it owns the verified free fallback order),
    // then CLI adapters.
    selectProvider(preferences = {}) {
        const now = Date.now();
        const candidates = this.availableProviders(now);

        if (preferences.providerId) {
            const h = this.handles.get(preferences.providerId);
            if (!h) throw new Error(`Unknown provider: ${preferences.providerId}`);
            if (!h.isSelectable(now)) {
                throw new ProviderFailure(`Provider ${preferences.providerId} is not selectable`, h.retryAt || 0);
            }
            return h;
        }

        if (preferences.adapterName) {
            const h = candidates.find((h) => h.id === preferences.adapterName);
            if (!h) throw new ProviderFailure(`Adapter ${preferences.adapterName} is not available`);
            return h;
        }

        if (preferences.type === 'fcc') {
            const fcc = candidates.filter((h) => h.type === 'fcc');
            if (!fcc.length) throw new ProviderFailure('No FCC provider is available');
            return this._pickModel(fcc, preferences.model);
        }

        if (preferences.type === 'cli') {
            const cli = candidates.filter((h) => h.type === 'cli');
            if (!cli.length) throw new ProviderFailure('No CLI adapter is available');
            return this._pickModel(cli, preferences.model);
        }

        const ordered = [...candidates].sort((a, b) => (a.type === b.type ? 0 : a.type === 'fcc' ? -1 : 1));
        if (!ordered.length) throw new ProviderFailure('No provider is available');
        return this._pickModel(ordered, preferences.model);
    }

    _pickModel(candidates, model) {
        if (model) {
            const match = candidates.find((h) => h.model === model);
            if (match) return match;
        }
        return candidates[0];
    }

    // Execute one task through the best available provider with bounded retries.
    // Retries on transient ProviderFailure; mandatory-review failures surface
    // immediately without further automatic retries.
    async execute(taskId, prompt, options = {}) {
        if (!this._autoContinue) {
            throw new ProviderFailure('Supervisor auto-continue is disabled; task requires manual start');
        }
        if (typeof taskId !== 'string' || !taskId) throw new Error('execute requires a non-empty taskId');
        if (typeof prompt !== 'string' || !prompt) throw new Error('execute requires a non-empty prompt');

        const maxRetries = Number.isFinite(Number(options.maxRetries)) ? Number(options.maxRetries) : this.maxRetries;
        let lastError = null;

        for (let attempt = 0; attempt < maxRetries; attempt++) {
            const now = Date.now();
            let handle;

            try {
                handle = this.selectProvider(options);
            } catch (error) {
                lastError = error;
                await this._sleep(RETRY_BASE_MS);
                continue;
            }

            try {
                // Re-confirm the effective route/model immediately before work.
                const info = await handle.provider.probe();
                const model = info.model;
                const patched = await handle.provider.work(model, prompt);

                const result = new SupervisionResult({
                    taskId,
                    providerId: handle.id,
                    model,
                    patched,
                    attempts: attempt + 1,
                    durationMs: Date.now() - now,
                });
                this.completed.set(taskId, result);
                handle.failures = 0;
                handle.retryAt = 0;
                handle.available = true;
                return result;
            } catch (error) {
                lastError = error;
                const isProviderFailure = error instanceof ProviderFailure;
                handle.failures += 1;

                if (isProviderFailure) {
                    // Mandatory review: never auto-execute, surface immediately.
                    if (error.message.includes('requires human approval')) {
                        handle.available = false;
                        handle.retryAt = error.retryAt || now + 86_400_000;
                        throw new ProviderFailure(
                            `Mandatory review required for ${handle.id}: ${error.message}`,
                            error.retryAt || 0
                        );
                    }
                    handle.retryAt =
                        error.retryAt && error.retryAt > 0 ? error.retryAt : now + RETRY_BASE_MS * (attempt + 1);
                }

                // Back off before the next attempt unless this is the last.
                if (attempt < maxRetries - 1) {
                    await this._sleep(RETRY_BASE_MS * (attempt + 1));
                }
            }
        }

        const message = lastError
            ? `Task ${taskId} failed after ${maxRetries} attempts (last: ${lastError.message})`
            : `Task ${taskId} failed after ${maxRetries} attempts`;
        const retryAt = lastError instanceof ProviderFailure && lastError.retryAt ? lastError.retryAt : 0;
        throw new ProviderFailure(message, retryAt);
    }

    // Run a batch of tasks sequentially, auto-continuing through transient
    // failures. Tasks that hit mandatory review stop the batch with a summary.
    async runBatch(tasks, options = {}) {
        const results = [];
        for (const task of tasks) {
            const { taskId, prompt } = task;
            const taskOptions = { ...options, ...(task.providerId ? { providerId: task.providerId } : {}) };
            try {
                const result = await this.execute(taskId, prompt, taskOptions);
                results.push({ taskId, ok: true, result });
            } catch (error) {
                results.push({ taskId, ok: false, error: String(error) });
                // Mandatory review halts the batch; caller must intervene.
                if (error instanceof ProviderFailure && error.message.includes('requires human approval')) {
                    break;
                }
            }
        }
        return results;
    }

    getStatus() {
        const now = Date.now();
        return {
            stateDir: this.stateDir,
            maxRetries: this.maxRetries,
            autoContinue: this._autoContinue,
            running: this.running,
            providers: [...this.handles.values()].map((h) => ({
                id: h.id,
                type: h.type,
                selectable: h.isSelectable(now),
                available: h.available,
                model: h.model,
                quota: h.quota,
                failures: h.failures,
                retryAt: h.retryAt,
                lastProbeAt: h.lastProbeAt,
                lastError: h.lastError,
            })),
            completed: this.completed.size,
        };
    }

    enableAutoContinue() {
        this._autoContinue = true;
    }

    disableAutoContinue() {
        this._autoContinue = false;
    }

    async _sleep(ms) {
        return new Promise((resolve) => setTimeout(resolve, ms));
    }
}

// ---------------------------------------------------------------------------
// Convenience: build a Supervisor from the canonical WolfOS adapter list.
// ---------------------------------------------------------------------------

export function buildWolfOSAdapterSupervisor({
    fccUrl,
    fccVersion,
    cliAdapters = [],
    stateDir = '.wolfos-supervisor',
} = {}) {
    const providers = [];
    if (fccUrl && fccVersion) {
        providers.push({ type: 'fcc', id: 'fcc-claude-code', url: fccUrl, version: fccVersion });
    }
    for (const adapter of cliAdapters) {
        providers.push({ type: 'cli', ...adapter });
    }
    return new Supervisor({ providers, stateDir });
}

export { DEFAULT_MAX_RETRIES, RETRY_BASE_MS };
