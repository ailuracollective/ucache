// ucache action entry point (JavaScript action, no dependencies).
//
// Why JavaScript and not composite? The runner injects the cache
// service credentials (ACTIONS_CACHE_URL / ACTIONS_RESULTS_URL and
// ACTIONS_RUNTIME_TOKEN) only into the environment of an action's
// entry process. Composite `run:` steps do not receive them (verified
// empirically against current runners), so a shell wrapper would run
// the binary without its GitHub backend. This entry point downloads
// the checksum-verified release binary and spawns it with the
// inherited environment intact.
//
// UCACHE_ACTION_MODE is "restore" (root action) or "save" (save/
// action, whose dist/index.js is a shim that sets it and requires
// this file).
'use strict';

const fs = require('fs');
const os = require('os');
const path = require('path');
const crypto = require('crypto');
const { spawnSync } = require('child_process');

function input(name) {
  return (process.env[`INPUT_${name.replace(/ /g, '_').toUpperCase()}`] || '').trim();
}

function lines(value) {
  return value
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
}

function fail(message) {
  console.error(`::error::ucache: ${message}`);
  process.exit(1);
}

async function download(url, dest) {
  const res = await fetch(url, { redirect: 'follow' });
  if (!res.ok) {
    throw new Error(`download failed with status ${res.status}: ${url}`);
  }
  fs.writeFileSync(dest, Buffer.from(await res.arrayBuffer()));
}

function setOutput(name, value) {
  if (process.env.GITHUB_OUTPUT) {
    fs.appendFileSync(process.env.GITHUB_OUTPUT, `${name}=${value}\n`);
  }
}

async function installBinary() {
  // A pre-compiled binary (e.g. built earlier in the same job by CI
  // dogfooding itself) skips the release download entirely.
  const provided = input('binary-path');
  if (provided) {
    const resolved = path.resolve(provided);
    if (!fs.existsSync(resolved)) {
      fail(`binary-path does not exist: ${provided}`);
    }
    console.log(`Using pre-compiled ucache binary: ${resolved}`);
    return resolved;
  }

  // Asset naming mirrors support::release::asset_name_for_host in
  // the Rust binary (its single tested definition). This copy exists
  // only because the asset must be named before it can be downloaded.
  const platformMap = { linux: 'linux', darwin: 'darwin', win32: 'windows' };
  const archMap = { x64: 'amd64', arm64: 'arm64' };
  const osName = platformMap[process.platform];
  const arch = archMap[process.arch];
  if (!osName || !arch) {
    fail(`unsupported runner ${process.platform}/${process.arch}`);
  }

  // An explicit version input wins; otherwise a version-tag action
  // ref pins the matching binary release, anything else uses latest.
  let version = input('version');
  if (!version) {
    const ref = process.env.GITHUB_ACTION_REF || '';
    version = /^v\d+\.\d+\.\d+/.test(ref) ? ref : 'latest';
  }

  const exe = process.platform === 'win32' ? 'ucache.exe' : 'ucache';
  const asset = `ucache-${osName}-${arch}${process.platform === 'win32' ? '.exe' : ''}`;
  const base =
    version === 'latest'
      ? 'https://github.com/ailuracollective/ucache/releases/latest/download'
      : `https://github.com/ailuracollective/ucache/releases/download/${version}`;

  const binDir = path.join(process.env.RUNNER_TEMP || os.tmpdir(), 'ucache-bin');
  fs.mkdirSync(binDir, { recursive: true });
  const assetPath = path.join(binDir, asset);
  const target = path.join(binDir, exe);

  console.log(`Downloading ${asset} from ${base}`);
  await download(`${base}/${asset}`, assetPath);
  await download(`${base}/checksums.txt`, path.join(binDir, 'checksums.txt'));

  const checksums = fs.readFileSync(path.join(binDir, 'checksums.txt'), 'utf8');
  const expected = checksums
    .split(/\r?\n/)
    .map((line) => line.trim().split(/\s+/))
    .find((parts) => parts[1] === asset || parts[1] === `*${asset}`);
  if (!expected) {
    fail(`no checksum entry for ${asset}`);
  }
  const actual = crypto
    .createHash('sha256')
    .update(fs.readFileSync(assetPath))
    .digest('hex');
  if (actual !== expected[0]) {
    fail(`checksum mismatch for ${asset}`);
  }

  fs.renameSync(assetPath, target);
  if (process.platform !== 'win32') {
    fs.chmodSync(target, 0o755);
  }
  return target;
}

async function main() {
  const mode = process.env.UCACHE_ACTION_MODE || 'restore';
  const binary = await installBinary();

  const args = lines(input('files')).map((f) => ['--file', f]).flat();
  for (const p of lines(input('path'))) args.push('--path', p);
  for (const e of lines(input('exclude'))) args.push('--exclude', e);
  if (input('allow-missing-files') === 'true') args.push('--allow-missing');

  const result = spawnSync(binary, ['--json', mode, '--key', input('key'), ...args], {
    encoding: 'utf8',
    env: process.env, // cache-service credentials injected for action entries
  });
  if (result.stdout) process.stdout.write(result.stdout);
  if (result.stderr) process.stderr.write(result.stderr);
  if (result.error) fail(result.error.message);
  if (result.status !== 0) process.exit(result.status ?? 1);

  let parsed;
  try {
    parsed = JSON.parse(result.stdout.trim());
  } catch {
    fail('ucache did not produce JSON output');
  }
  setOutput('status', parsed.status);
  setOutput('cache-key', parsed.cache_key);
  setOutput('fingerprint', parsed.fingerprint);
  if (mode === 'restore') {
    setOutput('cache-hit', parsed.status === 'hit' ? 'true' : 'false');
  }
  if (process.env.GITHUB_STEP_SUMMARY) {
    fs.appendFileSync(
      process.env.GITHUB_STEP_SUMMARY,
      `ucache ${mode}: status=${parsed.status} cache-key=${parsed.cache_key}\n`,
    );
  }
}

main().catch((error) => fail(error.message));
