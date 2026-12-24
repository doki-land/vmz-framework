/**
 * Node CLI command implementations .
 */

import { spawn } from 'node:child_process';
import { copyFileSync, existsSync, readFileSync, statSync } from 'node:fs';
import path from 'node:path';
import type { Cli, Command, CommandDiagnostic, ParsedOptions } from '@vmz/commander';
import { createCli } from '@vmz/commander';
import { registerApplicationCommands } from './application-cmd.js';
import { assembleDelivery, emitBuildProof } from '../workspace/build-assemble.js';
import { listenLocalStaticHost } from '../workspace/cdn-policy.js';
import { resolveCliLocalesRoot } from './cli-localize.js';
import { normalizeDeliveryAuthoring, resolveProfileArtifactDir, selectBuildProfile } from '../delivery/delivery-profile.js';
import { createDevSession } from '../dev/dev-session.js';
import { registerDocumentCommands } from '../document/document-cmd.js';
import { buildIntegratedDocuments, projectHasDocuments } from '../document/document-integrate.js';
import { registerExplainCommand } from './explain-cmd.js';
import { registerLibraryCommand } from './lib-cmd.js';
import { registerGithubActionsCommand } from './github-actions-cmd.js';
import { registerInitCommands } from './init-cmd.js';
import {
    createWorkspace,
    getProtocolVersions,
    HOST_PROTOCOL,
    materializeServeHostRuntime,
    materializeWechatPackaging,
    resolveNativePath,
} from '../workspace/public-api.js';
import { gateGlobalProjectCommand, getInvocationContext, isGlobalAllowedCommand } from '../workspace/invocation.js';
import { emitLocaleRuntimeModules, localeHasErrors } from '../locale/locale-check.js';
import { registerLocaleCommands } from '../locale/locale-cmd.js';
import { emitLocaleRouteRealization } from '../locale/locale-route-emit.js';
import { log } from '../workspace/log.js';
import { resolveCliLogLevel, setCliLogLevel } from '../workspace/log-level.js';
import { parseCliLogStyle, setCliLogStyle } from '../workspace/log-style.js';
import { ensureRuntimeCompanions, packFromDeploymentIr, packSsrFromDeploymentIr } from '../workspace/pack.js';
import { registerPlanCommands } from './plan-cmd.js';
import { loadVmzConfig } from '../workspace/plugin-host.js';
import { findAvailablePort } from '../workspace/port.js';
import { registerRefactorCommands } from './refactor-cmd.js';
import { registerArtifactCommands } from './release-cmd.js';
import { findFormatConfigRoot, readPackageMeta, resolveWorkspaceDirs } from '../workspace/resolve.js';
import { emitRouteCatalog } from '../workspace/route-catalog-emit.js';
import { resolveCoreRuntimeDist } from '../workspace/runtime-dist.js';
import { registerTestCommand } from './test-cmd.js';
import { emitStaticBootstrapEntries } from '../workspace/static-emit.js';

export function printGlobalHelp(): Promise<number> {
    return buildProductCli({ mode: 'global' }).parse(['help']);
}

export function printProjectHelp(): Promise<number> {
    return buildProductCli({ mode: 'project' }).parse(['help']);
}

/** @deprecated use printProjectHelp / printGlobalHelp */
export function printHelp(): Promise<number> {
    return printProjectHelp();
}

type Workspace = ReturnType<typeof createWorkspace>;

function buildProductCli(opts: { mode?: 'global' | 'project' } = {}): Cli {
    const mode = opts.mode === 'global' ? 'global' : 'project';
    const introId = mode === 'global' ? 'cli.intro.global' : 'cli.intro.project';
    const cli = createCli('vmz')
        .locales(resolveCliLocalesRoot(), {
            envKeys: ['VMZ_LOCALE', 'LOCALE', 'LANG', 'LC_ALL'],
        })
        .onDiagnostic((diagnostic, context) => {
            log.diagnostic(diagnostic, { locale: context.locale });
        })
        .intro(introId);

    // Global install: only version (help is derived). Project commands need a project bin.
    if (mode === 'global') {
        cli.command('version', 'cli.cmd.version').action(() => cmdVersion());
        return cli;
    }

    const withCoreOpts = (cmd: Command) =>
        cmd
            .option('--out-dir, -o <dir>', 'cli.opt.out-dir')
            .option('--release', 'cli.opt.release')
            .option('--profile <name>', 'cli.opt.profile')
            .option('--target <id>', 'cli.opt.target')
            .option('--origin <url>', 'cli.opt.origin')
            .option('--check', 'cli.opt.check')
            .option('--deny-warnings', 'cli.opt.deny-warnings');

    const withServeExtras = (cmd: Command) =>
        cmd.option('--host <host>', 'cli.opt.host').option('--port <port>', 'cli.opt.port').option('--poll-ms <ms>', 'cli.opt.poll-ms').option('--build', 'cli.opt.build');

    withCoreOpts(cli.command('check', 'cli.cmd.check'))
        .option('--level <level>', 'cli.opt.level')
        .option('--info', 'cli.opt.info-level')
        .option('--style <style>', 'cli.opt.diag-style')
        .action((options) => cmdCheck(options));
    withCoreOpts(cli.command('build', 'cli.cmd.build')).action((options) => cmdBuild(options));
    withServeExtras(withCoreOpts(cli.command('serve', 'cli.cmd.serve'))).action((options) => cmdServe(options));
    withServeExtras(withCoreOpts(cli.command('dev', 'cli.cmd.dev'))).action((options) => cmdDev(options));
    withCoreOpts(cli.command('format', 'cli.cmd.format'))
        .option('--rust', 'cli.opt.format-rust')
        .option('--no-javascript', 'cli.opt.format-no-javascript')
        .option('--no-rust', 'cli.opt.format-no-rust')
        .option('--no-vmz', 'cli.opt.format-no-vmz')
        .action((options) => cmdFormat(options));
    withCoreOpts(cli.command('lint', 'cli.cmd.lint'))
        .option('--level <level>', 'cli.opt.level')
        .option('--info', 'cli.opt.info-level')
        .option('--style <style>', 'cli.opt.diag-style')
        .action((options) => cmdLint(options));

    registerTestCommand(cli);
    registerDocumentCommands(cli.command('document|docs', 'cli.cmd.document'));
    registerLocaleCommands(cli.command('locale|locales', 'cli.cmd.locale'));
    registerPlanCommands(cli.command('plan', 'cli.cmd.plan'));
    registerApplicationCommands(cli.command('application|applications|app', 'cli.cmd.application'));
    registerArtifactCommands(cli.command('artifact|artifacts|release', 'cli.cmd.artifact'));
    registerRefactorCommands(cli.command('refactor', 'cli.cmd.refactor'));
    registerExplainCommand(cli);
    registerLibraryCommand(cli);
    registerGithubActionsCommand(cli);
    registerInitCommands(cli.command('init', 'cli.cmd.init'));

    cli.command('version', 'cli.cmd.version').action(() => cmdVersion());
    return cli;
}

export async function runCli(
    argv: string[],
    opts: {
        cwd?: string;
        thisPackageRoot?: string;
        reexec?: (bin: string, argv: string[]) => Promise<number>;
    } = {},
): Promise<number> {
    const [cmd] = argv;
    const inv = getInvocationContext({
        cwd: opts.cwd,
        thisPackageRoot: opts.thisPackageRoot,
    });

    if (cmd && !isHelpToken(cmd) && cmd !== 'version' && cmd !== '-V' && cmd !== '--version' && !isGlobalAllowedCommand(cmd)) {
        const gated = await gateGlobalProjectCommand({
            argv,
            cwd: opts.cwd,
            thisPackageRoot: opts.thisPackageRoot,
            reexec: opts.reexec,
            logError: (msg) => log.error(msg),
        });
        if (gated.action === 'exit') return gated.code;
    }

    // Normalize version aliases onto the registered `version` command.
    const normalized = cmd === '-V' || cmd === '--version' ? ['version', ...argv.slice(1)] : argv;

    const mode = inv.mode === 'global' ? 'global' : 'project';
    return buildProductCli({ mode }).parse(normalized);
}

function isHelpToken(token: string): boolean {
    return token === 'help' || token === '-h' || token === '--help';
}

function cmdVersion(): number {
    const native = getProtocolVersions();
    console.log(`vmz host ${HOST_PROTOCOL}`);
    console.log(
        `native host=${native.hostProtocol} compiler=${native.compilerProtocol} program_ir=${native.programIrSchema} plugin=${native.pluginProtocol}`,
    );
    return 0;
}

function applyInspectLogOptions(args: ParsedOptions): number | null {
    const level = resolveCliLogLevel({ level: args.level, info: Boolean(args.info) });
    if (level == null) {
        log.errorId('cli.err.invalid_level', { level: String(args.level ?? '') });
        return 1;
    }
    setCliLogLevel(level);
    const style = parseCliLogStyle(args.style);
    if (style == null) {
        log.errorId('cli.err.invalid_style', { style: String(args.style ?? '') });
        return 1;
    }
    setCliLogStyle(style);
    return null;
}

async function cmdCheck(args: ParsedOptions): Promise<number> {
    const optsErr = applyInspectLogOptions(args);
    if (optsErr != null) return optsErr;
    const pathArg = args._[0] ?? '.';
    const { project, outDir } = resolveWorkspaceDirs({
        path: pathArg,
        outDir: typeof args['out-dir'] === 'string' ? args['out-dir'] : undefined,
    });
    const meta = readPackageMeta(project);
    log.info(`check ${project}${meta?.name ? ` (${meta.name})` : ''}`);
    const cfg = await loadVmzConfig(project);
    const ws = createWorkspace({ root: project, outDir });
    try {
        return runWithPlugins(ws, cfg, project, outDir, async () => {
            const report = ws.check();
            const { checkLocales, localeHasErrors } = await import('../locale/locale-check.js');
            const localeReport = checkLocales({ projectRoot: project, checkUnused: false });
            // Locale policy is first-class: missing /locales is warning (not silent), hard errors still fail.
            const errors =
                log.diagnostics([...(report.diagnostics ?? []), ...(localeReport.diagnostics ?? [])]) ||
                (localeHasErrors(localeReport) ? 1 : 0);
            log.info(`checked ${report.filesChecked} file(s)`);
            return errors ? 1 : 0;
        });
    } finally {
        ws.dispose();
    }
}

/** Dedupe locale/build diagnostics by code+path+message (runtime + route emit both report missing manifest). */
function dedupeDiagnostics(list: CommandDiagnostic[]): CommandDiagnostic[] {
    const seen = new Set<string>();
    const out: CommandDiagnostic[] = [];
    for (const d of list || []) {
        const key = `${d.code || ''}\0${d.path || ''}\0${d.message || ''}\0${d.severity || ''}`;
        if (seen.has(key)) continue;
        seen.add(key);
        out.push(d);
    }
    return out;
}

async function runWithPlugins(
    ws: Workspace,
    cfg: Awaited<ReturnType<typeof loadVmzConfig>>,
    project: string,
    outDir: string,
    fn: () => Promise<number> | number,
): Promise<number> {
    const { applyPlugins } = await import('../workspace/plugin-host.js');
    const { plugins, engines } = cfg;
    if (plugins.length) {
        await applyPlugins(ws, plugins, { project, outDir, engines });
    }
    return await fn();
}

async function cmdBuild(args: ParsedOptions): Promise<number> {
    const pathArg = args._[0] ?? '.';
    const targetRaw = typeof args.target === 'string' ? args.target : 'browser';
    if (targetRaw !== 'browser' && targetRaw !== 'mini-program-wechat') {
        log.errorId('cli.err.unknown_target', { target: String(targetRaw) });
        return 1;
    }
    const wechatPack = targetRaw === 'mini-program-wechat';
    const { project, outDir: outDirRoot } = resolveWorkspaceDirs({
        path: pathArg,
        outDir: typeof args['out-dir'] === 'string' ? args['out-dir'] : undefined,
    });
    const cfg = await loadVmzConfig(project);
    const cliProfile = typeof args.profile === 'string' ? args.profile : '';
    const norm = normalizeDeliveryAuthoring(cfg.delivery ?? null);
    if (!norm.ok) {
        log.diagnostics(norm.diagnostics ?? []);
        log.error('delivery authoring invalid');
        return 1;
    }
    const selected = selectBuildProfile(norm.table, cliProfile);
    if (!selected.ok) {
        log.diagnostics(selected.diagnostics ?? []);
        log.error(`unknown build --profile ${cliProfile || norm.table.default}`);
        return 1;
    }
    const outDir = resolveProfileArtifactDir(outDirRoot, selected.profile);
    log.info(
        `build ${project} → ${outDir}${wechatPack ? ' (target=mini-program-wechat)' : ''} (out-dir=${outDirRoot}, name=${selected.profile.name})`,
    );
    if (wechatPack) materializeWechatPackaging(project, cfg.delivery);
    const ws = createWorkspace({ root: project, outDir });
    try {
        log.info(`delivery profile ${selected.selection.profileId} (assembly=${selected.selection.assembly}, name=${selected.profile.name})`);

        const code = await runWithPlugins(ws, cfg, project, outDir, () => {
            const report = ws.build(Boolean(args.release));
            const errors = log.diagnostics(report.diagnostics ?? []);
            if (errors) return 1;
            for (const p of report.emitted ?? []) {
                console.log(`emitted ${p}`);
            }
            log.info(`build ok (${(report.emitted ?? []).length} file(s))`);
            return 0;
        });
        if (code !== 0) return code;
        const localeEmit = emitLocaleRuntimeModules(project, outDir);
        const localeRoutes = emitLocaleRouteRealization(project, outDir, {
            origin: typeof args.origin === 'string' ? args.origin : undefined,
        });
        // Always surface locale diagnostics (warnings included) — missing /locales must not be silent.
        // Dedupe: runtime emit + route realization both report the same missing-manifest warning.
        const localeDiags = dedupeDiagnostics([...(localeEmit.diagnostics ?? []), ...(localeRoutes.diagnostics ?? [])]);
        log.diagnostics(localeDiags);
        if (!localeEmit.ok || localeHasErrors({ diagnostics: localeEmit.diagnostics })) {
            log.error('locale runtime emit failed');
            return 1;
        }
        if (localeEmit.written.length) {
            log.info(`locale runtime emit (${localeEmit.written.length} module(s))`);
        }
        if (!localeRoutes.ok) {
            log.error('locale route realization emit failed');
            return 1;
        }
        if (localeRoutes.written.length) {
            log.info(`locale route realization (${localeRoutes.written.length} artifact(s))`);
        }
        const routeCatalog = emitRouteCatalog(outDir);
        if (!routeCatalog.ok) {
            log.error(routeCatalog.error || 'route catalog emit failed');
            return 1;
        }
        if (routeCatalog.written.length) {
            log.info(`route catalog (${routeCatalog.written.length} artifact(s))`);
        }
        if (!wechatPack) {
            try {
                // Node graph must be packed before any SSR consumer (document
                // build, static emit, render host) imports a compiled chunk.
                ensureRuntimeCompanions(outDir, resolveCoreRuntimeDist());
                const nodePack = packSsrFromDeploymentIr(outDir, { projectRoot: project });
                log.info(
                    `node pack ok (entries=${nodePack.manifest.entryCount}, chunks=${nodePack.manifest.chunkCount}, digest=${String(nodePack.manifest.packDigest).slice(0, 12)}…)`,
                );
            } catch (err) {
                log.error(`node pack failed: ${err instanceof Error ? err.message : String(err)}`);
                return 1;
            }
        }
        if (projectHasDocuments(project)) {
            const docs = await buildIntegratedDocuments({ projectRoot: project, outDir, engines: cfg.engines });
            if (!docs.ok) return 1;
        }

        if (wechatPack) {
            if (typeof ws.lowerMiniprogramWechatPackaging !== 'function') {
                log.error('wechat pack: workspace missing lowerMiniprogramWechatPackaging');
                return 1;
            }
            let report;
            try {
                const raw = ws.lowerMiniprogramWechatPackaging();
                report = typeof raw === 'string' ? JSON.parse(raw) : raw;
            } catch (err) {
                log.error(`wechat pack failed: ${err instanceof Error ? err.message : String(err)}`);
                return 1;
            }
            log.diagnostics(report.diagnostics ?? []);
            if (report.status !== 'ready') {
                log.error(`wechat pack ${report.status || 'failed'}`);
                return 1;
            }
            const packRoot = report.packRoot || 'dist/wechat';
            log.info(`wechat pack ok → ${path.join(project, packRoot)} (open in WeChat DevTools)`);
            return 0;
        }

        let pack = null;
        try {
            // Browser pack entries are the static bootstrap modules; static emit
            // runs after pack (HTML resolves `_vmz/pack/`), so write them first.
            emitStaticBootstrapEntries(outDir);
            pack = packFromDeploymentIr(outDir, {
                release: Boolean(args.release),
                profileId: selected.selection.profileId,
                assembly: selected.selection.assembly,
                projectRoot: project,
            });
            log.info(
                `pack ok (entries=${pack.manifest.entryCount}, chunks=${pack.manifest.chunkCount}, digest=${String(pack.manifest.packDigest).slice(0, 12)}…)`,
            );
        } catch (err) {
            log.error(`pack failed: ${err instanceof Error ? err.message : String(err)}`);
            return 1;
        }

        const origin = typeof args.origin === 'string' ? args.origin : undefined;
        let assemble = null;
        try {
            if (selected.selection.assembly === 'web-static') {
                log.info(`static emit ${outDir}`);
            }
            assemble = await assembleDelivery(outDir, {
                selection: selected.selection,
                profile: {
                    ...selected.profile,
                    sources:
                        (selected.profile as { sources?: unknown }).sources ||
                        (norm.table.sugar ? (norm.table.profiles[norm.table.default] as { sources?: unknown } | undefined)?.sources : null),
                },
                siteId: cfg.application?.id || undefined,
                origin,
                pack: pack.manifest,
                projectRoot: project,
            });
            for (const step of assemble.manifest.steps || []) {
                if (step.kind === 'web-static') {
                    log.info(`static ok (${step.htmlFiles} html, ${step.skipped} skipped, digest=${String(step.digest).slice(0, 12)}…)`);
                } else if (step.kind === 'site-delivery' && step.digest) {
                    log.info(`site-delivery ok (digest=${String(step.digest).slice(0, 12)}…)`);
                }
            }
        } catch (err) {
            log.error(`assemble failed: ${err instanceof Error ? err.message : String(err)}`);
            return 1;
        }

        const proof = emitBuildProof(outDir, {
            selection: selected.selection,
            pack: pack.manifest,
            assemble: assemble.manifest,
            release: Boolean(args.release),
        });
        log.info(`build-proof ok (profile=${proof.proof.profileId}, slots=${proof.proof.semanticIds.join(',')})`);
        return 0;
    } finally {
        ws.dispose();
    }
}

async function cmdServe(args: ParsedOptions): Promise<number> {
    const pathArg = args._[0] ?? '.';
    if (args.build) {
        const code = await cmdBuild(args);
        if (code !== 0) return code;
    }
    const { project, outDir: outDirRoot } = resolveWorkspaceDirs({
        path: pathArg,
        outDir: typeof args['out-dir'] === 'string' ? args['out-dir'] : undefined,
    });
    const cfg = await loadVmzConfig(project);
    const cliProfile = typeof args.profile === 'string' ? args.profile : '';
    const norm = normalizeDeliveryAuthoring(cfg.delivery ?? null);
    if (!norm.ok) {
        log.diagnostics(norm.diagnostics ?? []);
        log.error('delivery authoring invalid');
        return 1;
    }
    const selected = selectBuildProfile(norm.table, cliProfile);
    if (!selected.ok) {
        log.diagnostics(selected.diagnostics ?? []);
        log.error(`unknown build --profile ${cliProfile || norm.table.default}`);
        return 1;
    }
    const outDir = resolveProfileArtifactDir(outDirRoot, selected.profile);
    const host = typeof args.host === 'string' ? args.host : '127.0.0.1';
    const portLocked = Object.hasOwn(args, 'port');
    let port;
    if (portLocked) {
        port = Number(args.port);
        if (!Number.isInteger(port) || port < 1 || port > 65535) {
            log.error(`invalid --port ${String(args.port)}`);
            return 1;
        }
    } else {
        const preferred = 5173;
        port = await findAvailablePort(host, preferred);
        if (port !== preferred) {
            log.info(`port ${preferred} busy → using ${port}`);
        }
    }
    // `web-static` assemblies are pruned for delivery: the Node runtime face, page
    // modules and `_vmz/pack-node/` are deliberately absent, so spawning the SSR
    // host here fails with `ERR_MODULE_NOT_FOUND`. Serve the emitted HTML instead.
    if (readAssembleAssembly(outDir) === 'web-static') {
        return await serveWebStaticArtifact(outDir, host, port);
    }
    const hostJs = path.join(outDir, 'vmz-serve-host.mjs');
    {
        try {
            materializeServeHostRuntime(outDir);
            log.info(`materialized ${hostJs} from @vmz/core (release builds omit it)`);
        } catch (err) {
            log.error(
                `missing ${hostJs} — run \`vmz build\` (without --release) or ensure @vmz/core is installed (${err instanceof Error ? err.message : err})`,
            );
            return 1;
        }
    }
    log.info(`serve http://${host}:${port}`);
    const node = process.env.VMZ_NODE || process.execPath;
    const child = spawn(node, [hostJs], {
        cwd: project,
        env: {
            ...process.env,
            VMZ_DIST: outDir,
            VMZ_PORT: String(port),
            VMZ_HOST: host,
            VMZ_PROJECT_ROOT: project,
            VMZ_NATIVE_NODE: resolveNativePath(),
        },
        stdio: 'inherit',
    });

    return await new Promise((resolve) => {
        const shutdown = () => {
            child.kill();
        };
        process.once('SIGINT', shutdown);
        process.once('SIGTERM', shutdown);
        child.on('exit', (code, signal) => {
            process.off('SIGINT', shutdown);
            process.off('SIGTERM', shutdown);
            if (signal) resolve(0);
            else resolve(code ?? 1);
        });
    });
}

/** `assembly` recorded by the last build at this artifact dir, or `''` when absent. */
function readAssembleAssembly(outDir: string): string {
    try {
        const raw = JSON.parse(readFileSync(path.join(outDir, '_vmz', 'assemble-manifest.json'), 'utf8'));
        return typeof raw?.assembly === 'string' ? raw.assembly : '';
    } catch {
        return '';
    }
}

/**
 * Preview a pruned `web-static` artifact through the CDN policy of the build:
 * per-route HTML, real 404 document, cache headers. No SSR host is involved.
 */
async function serveWebStaticArtifact(outDir: string, host: string, port: number): Promise<number> {
    if (!existsSync(path.join(outDir, 'index.html'))) {
        log.error(`missing ${path.join(outDir, 'index.html')} — run \`vmz build --profile static\` first`);
        return 1;
    }
    let policy: Record<string, unknown> = {};
    const policyPath = path.join(outDir, '_vmz', 'cdn-policy-manifest.json');
    if (existsSync(policyPath)) {
        try {
            policy = JSON.parse(readFileSync(policyPath, 'utf8'));
        } catch (err) {
            log.error(`invalid ${policyPath}: ${err instanceof Error ? err.message : String(err)}`);
            return 1;
        }
    }
    let server;
    try {
        server = await listenLocalStaticHost(outDir, policy, { host, port });
    } catch (err) {
        log.error(`serve failed on ${host}:${port}: ${err instanceof Error ? err.message : String(err)}`);
        return 1;
    }
    log.info(`serve static ${server.baseUrl} (web-static artifact, no SSR host)`);
    return await new Promise((resolve) => {
        const shutdown = () => {
            server.close().then(
                () => resolve(0),
                () => resolve(1),
            );
        };
        process.once('SIGINT', shutdown);
        process.once('SIGTERM', shutdown);
    });
}

async function cmdDev(args: ParsedOptions): Promise<number> {
    const pathArg = args._[0] ?? '.';
    const { project, outDir: outDirRoot } = resolveWorkspaceDirs({
        path: pathArg,
        outDir: typeof args['out-dir'] === 'string' ? args['out-dir'] : undefined,
    });
    const cfg = await loadVmzConfig(project);
    const cliProfile = typeof args.profile === 'string' ? args.profile : '';
    const norm = normalizeDeliveryAuthoring(cfg.delivery ?? null);
    if (!norm.ok) {
        log.diagnostics(norm.diagnostics ?? []);
        log.error('delivery authoring invalid');
        return 1;
    }
    const selected = selectBuildProfile(norm.table, cliProfile);
    if (!selected.ok) {
        log.diagnostics(selected.diagnostics ?? []);
        log.error(`unknown build --profile ${cliProfile || norm.table.default}`);
        return 1;
    }
    const outDir = resolveProfileArtifactDir(outDirRoot, selected.profile);
    const host = typeof args.host === 'string' ? args.host : '127.0.0.1';
    const portLocked = Object.hasOwn(args, 'port');
    let port;
    if (portLocked) {
        port = Number(args.port);
        if (!Number.isFinite(port) || port <= 0) {
            log.error(`invalid --port ${String(args.port)}`);
            return 1;
        }
    } else {
        const preferred = 5173;
        port = await findAvailablePort(host, preferred);
        if (port !== preferred) {
            log.info(`port ${preferred} busy → using ${port}`);
        }
    }
    const pollMs = Number(args['poll-ms'] ?? 300);
    const targetRaw = typeof args.target === 'string' ? args.target : 'browser';
    if (targetRaw !== 'browser' && targetRaw !== 'mini-program-wechat') {
        log.errorId('cli.err.unknown_target', { target: String(targetRaw) });
        return 1;
    }

    const ac = new AbortController();
    const onSig = () => {
        log.info('shutting down…');
        ac.abort();
    };
    process.on('SIGINT', onSig);
    process.on('SIGTERM', onSig);

    const session = createDevSession({
        project,
        outDir,
        host,
        port,
        pollMs,
        target: targetRaw,
        delivery: cfg.delivery,
        signal: ac.signal,
    });

    try {
        await session.start();
        return 0;
    } catch (err) {
        if (ac.signal.aborted) return 0;
        // Config/plugin failures carry a product diagnostic: let the CLI boundary print once.
        if (err && typeof err === 'object' && 'diagnostic' in err) throw err;
        log.error(String(err));
        return 1;
    } finally {
        process.off('SIGINT', onSig);
        process.off('SIGTERM', onSig);
        await session.stop();
    }
}

async function cmdFormat(args: ParsedOptions): Promise<number> {
    const rawPath = args._[0];
    if (typeof rawPath !== 'string' || rawPath.trim() === '') {
        log.error('format: explicit <file|dir> path required — no implicit workspace scope (pass `.` for the current directory)');
        return 1;
    }
    const target = path.resolve(process.cwd(), rawPath);
    if (!existsSync(target)) {
        log.error(`format: path does not exist: ${target}`);
        return 1;
    }
    if (args.rust && args['no-rust']) {
        log.error('format: conflicting `--rust` and `--no-rust`');
        return 1;
    }
    const startDir = statSync(target).isDirectory() ? target : path.dirname(target);
    const configRoot = findFormatConfigRoot(startDir);
    const checkOnly = Boolean(args.check);
    log.info(`format ${target}${checkOnly ? ' --check' : ''}`);
    const { runFormatCommand } = await import('./format-cmd.js');
    return runFormatCommand({
        target,
        configRoot,
        check: checkOnly,
        overrides: {
            javascript: args['no-javascript'] ? false : undefined,
            rust: args.rust ? true : args['no-rust'] ? false : undefined,
            vmz: args['no-vmz'] ? false : undefined,
        },
    });
}

function cmdLint(args: ParsedOptions): number {
    const optsErr = applyInspectLogOptions(args);
    if (optsErr != null) return optsErr;
    const pathArg = args._[0] ?? '.';
    const { project, outDir } = resolveWorkspaceDirs({
        path: pathArg,
        outDir: typeof args['out-dir'] === 'string' ? args['out-dir'] : undefined,
    });
    const denyWarnings = Boolean(args['deny-warnings']);
    log.info(`lint ${project}`);
    const ws = createWorkspace({ root: project, outDir });
    try {
        const report = ws.lint(denyWarnings);
        const errors = log.diagnostics(report.diagnostics ?? [], { denyWarnings });
        log.info(`linted ${report.filesChecked} file(s)`);
        return errors ? 1 : 0;
    } finally {
        ws.dispose();
    }
}
