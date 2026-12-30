#!/usr/bin/env node
import { Supervisor, buildWolfOSAdapterSupervisor } from './supervisor.mjs';

const USAGE = `
WolfOS autonomous multi-agent supervisor

Usage:
  node scripts/supervisor/index.mjs probe [--fcc-url URL --fcc-version VER] [--adapter id:exec:args...]
  node scripts/supervisor/index.mjs exec <taskId> "<prompt>" [--provider id] [--type fcc|cli]
  node scripts/supervisor/index.mjs status

Options:
  --fcc-url URL        FCC loopback base URL (default: http://127.0.0.1:8080)
  --fcc-version VER    Expected FCC OpenAPI version
  --adapter SPEC       Register a CLI adapter: id:executable:arg1,arg2,...
  --provider ID        Provider to use for exec
  --type TYPE          Provider type preference: fcc | cli

All routes are verified free-only; zero additional charge is enforced.
Mandatory-review (approval_required) providers are never auto-executed.
`;

function parseArgs(argv) {
    const opts = {};
    const positionals = [];
    for (let i = 0; i < argv.length; i++) {
        const a = argv[i];
        if (a === '--fcc-url') opts.fccUrl = argv[++i];
        else if (a === '--fcc-version') opts.fccVersion = argv[++i];
        else if (a === '--adapter') {
            const spec = argv[++i];
            const parts = spec.split(':');
            if (parts.length < 2) throw new Error(`Invalid --adapter spec: ${spec}`);
            opts.cliAdapters = opts.cliAdapters || [];
            opts.cliAdapters.push({
                id: parts[0],
                executable: parts[1],
                args: parts[2] ? parts[2].split(',') : [],
            });
        } else if (a === '--provider') opts.providerId = argv[++i];
        else if (a === '--type') opts.type = argv[++i];
        else if (a === '--help' || a === '-h') {
            console.log(USAGE);
            process.exit(0);
        } else if (!a.startsWith('--')) {
            positionals.push(a);
        }
    }
    return { opts, positionals };
}

async function main() {
    const { opts, positionals } = parseArgs(process.argv.slice(2));
    const command = positionals[0];

    const supervisor = buildWolfOSAdapterSupervisor({
        fccUrl: opts.fccUrl || 'http://127.0.0.1:8080',
        fccVersion: opts.fccVersion,
        cliAdapters: opts.cliAdapters || [],
    });

    if (command === 'probe') {
        const results = await supervisor.probeAll();
        console.log(JSON.stringify(results, null, 2));
        const anyOk = results.some((r) => r.ok);
        process.exit(anyOk ? 0 : 1);
    }

    if (command === 'exec') {
        const taskId = positionals[1];
        const prompt = positionals[2];
        if (!taskId || !prompt) {
            console.error(USAGE);
            process.exit(2);
        }
        try {
            const result = await supervisor.execute(taskId, prompt, {
                providerId: opts.providerId,
                type: opts.type,
            });
            console.log(JSON.stringify(result, null, 2));
            process.exit(0);
        } catch (error) {
            console.error(JSON.stringify({ error: String(error) }, null, 2));
            process.exit(error instanceof Error && error.retryAt ? 75 : 1);
        }
    }

    if (command === 'status') {
        console.log(JSON.stringify(supervisor.getStatus(), null, 2));
        process.exit(0);
    }

    console.error(USAGE);
    process.exit(2);
}

main().catch((error) => {
    console.error(`Supervisor fatal: ${error}`);
    process.exit(1);
});
