import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { isAbsolute } from 'node:path';

const execute = promisify(execFile);
export const recheckMs = 30 * 60 * 1000;
export const adapterNames = ['codex', 'fcc-claude-code', 'copilot-student', 'opencode', 'evren'];

function isFreeRoute(model) {
    return typeof model === 'string' && (
        /^(kilo|open_router)\/[a-z0-9_.-]+\/[a-z0-9_.-]+:free$/i.test(model) ||
        model === 'kilo/kilo-auto/free' || model === 'open_router/openrouter/free'
    );
}

function retryTime(value, now = Date.now()) {
    if (typeof value !== 'string' || !value.trim()) return 0;
    const seconds = Number(value);
    return Number.isFinite(seconds) ? now + Math.max(0, seconds) * 1000 : Date.parse(value) || 0;
}

export class ProviderFailure extends Error {
    constructor(message, retryAt = 0) {
        super(message);
        this.retryAt = retryAt;
    }
}

export function fccRouting(config, catalog) {
    const field = (key) => config.fields.find((entry) => entry.key === key)?.value;
    const fallbackField = field('MODEL_FALLBACKS');
    const fallbacks = typeof fallbackField === 'string' ? JSON.parse(fallbackField) : fallbackField;
    const defaults = ['MODEL', 'MODEL_FABLE', 'MODEL_OPUS', 'MODEL_SONNET', 'MODEL_HAIKU']
        .map(field).filter(Boolean);
    if (!Array.isArray(fallbacks) || fallbacks.length === 0) {
        throw new ProviderFailure('FCC automatic fallback order is unavailable');
    }
    const ordered = [...new Set([...fallbacks.map((entry) => entry.model), ...defaults])];
    if (!field('MODEL') || !ordered.every(isFreeRoute)) {
        throw new ProviderFailure('FCC has a default, tier override, or fallback without a verified free route');
    }
    return ordered.filter((model) => catalog.models.includes(model));
}

export class FccProvider {
    constructor(url, version) {
        const address = new URL(url);
        if (address.protocol !== 'http:' || address.hostname !== '127.0.0.1' || address.origin !== url) {
            throw new Error('FCC must use its loopback origin');
        }
        this.url = url;
        this.version = version;
    }

    async request(path, body) {
        const response = await fetch(this.url + path, {
            method: body ? 'POST' : 'GET',
            redirect: 'error',
            signal: AbortSignal.timeout(body ? 240_000 : 12_000),
            headers: body ? { 'Content-Type': 'application/json' } : {},
            body: body ? JSON.stringify(body) : undefined,
        });
        if (!response.ok) {
            throw new ProviderFailure(`FCC ${path} returned HTTP ${response.status}`,
                retryTime(response.headers.get('retry-after')));
        }
        return response.json();
    }

    async probe() {
        const [spec, config, catalog] = await Promise.all([
            this.request('/openapi.json'), this.request('/admin/api/config'), this.request('/admin/api/models'),
        ]);
        if (spec.info.version !== this.version || !spec.paths['/v1/chat/completions']?.post) {
            throw new ProviderFailure('FCC chat routing contract changed');
        }
        const models = fccRouting(config, catalog);
        if (!models.length) throw new ProviderFailure('FCC catalog advertises no eligible route');
        return { models, quota: 'unpublished', model: models[0] };
    }

    async work(_model, prompt) {
        // Recheck the effective route immediately before inference. FCC owns the fallback order.
        const { model } = await this.probe();
        const response = await this.request('/v1/chat/completions', {
            model, stream: false, max_tokens: 8192,
            messages: [{ role: 'user', content: prompt }],
        });
        const choice = response.choices?.[0];
        if (choice?.finish_reason !== 'stop' || typeof choice.message?.content !== 'string') {
            throw new ProviderFailure('FCC returned no complete patch');
        }
        return choice.message.content;
    }
}

export class CliProvider {
    constructor(config) {
        if (!isAbsolute(config.executable) || /\.(bat|cmd|ps1)$/i.test(config.executable) ||
            !Array.isArray(config.args) || !config.args.every((arg) => typeof arg === 'string')) {
            throw new Error(`Invalid executable or arguments for ${config.id}`);
        }
        this.config = config;
    }

    async invoke(operation, input) {
        const { executable, args, id } = this.config;
        // Only a trusted local adapter is executable. Model content travels via stdin.
        let result;
        try {
            result = await new Promise((resolve, reject) => {
                const child = execute(executable, [...args, operation], {
                    encoding: 'utf8', windowsHide: true, maxBuffer: 512 * 1024,
                    timeout: operation === 'probe' ? 20_000 : 240_000,
                });
                child.once('error', reject);
                let stdout = '';
                child.stdout.on('data', (data) => { stdout += data; });
                child.on('close', (code) => code === 0 ? resolve(JSON.parse(stdout)) : reject(new Error('exit')));
                child.stdin.on('error', reject);
                child.stdin.end(JSON.stringify(input));
            });
        } catch {
            throw new ProviderFailure(`${id} ${operation} failed`);
        }
        const retryAt = Date.parse(result?.retryAt) || 0;
        if (result?.status === 'approval_required') {
            throw new ProviderFailure(`${id} requires human approval`, retryAt);
        }
        if (result?.status !== 'ready') throw new ProviderFailure(`${id} is unavailable`, retryAt);
        return result;
    }

    async probe() {
        const result = await this.invoke('probe', { version: 1 });
        if (result.version !== 1 || result.zeroAdditionalCharge !== true || result.enforced !== true ||
            !['available', 'unlimited'].includes(result.quota) || !Array.isArray(result.models) ||
            !result.models.length || !result.models.every((model) => typeof model === 'string' && model)) {
            throw new ProviderFailure(`${this.config.id} has no verified spending or quota guard`);
        }
        return { ...result, model: result.models[0] };
    }

    async work(model, prompt) {
        if (model !== (await this.probe()).model) throw new ProviderFailure('Adapter model list changed');
        const result = await this.invoke('work', { version: 1, model, prompt });
        if (typeof result.patch !== 'string' || result.model !== model) {
            throw new ProviderFailure('Adapter returned no patch for the authorized model');
        }
        return result.patch;
    }
}
