// Check a release before .github/workflows/release.yml publishes it: every
// platform's bundles and signatures are uploaded, and latest.json gives the
// updater a matching bundle and signature on every platform. A build that
// failed, or two jobs that raced on latest.json, fail this check and leave the
// release a draft.
//
//   bun scripts/check-release.ts <release id>
//
// Needs `gh` signed in (GH_TOKEN in CI). The version and product name come from
// the checkout, which must be the commit the release was built from.

import { $ } from 'bun';

type Asset = { id: number; name: string; state: string };
type Release = { tag_name: string; assets: Asset[] };
type Manifest = {
  version?: string;
  platforms?: Record<string, { url?: string; signature?: string }>;
};

const releaseId = process.argv[2];
if (!releaseId || !/^\d+$/.test(releaseId))
  fail('usage: bun scripts/check-release.ts <release id>');

const { version } = await Bun.file('package.json').json();
const { productName } = await Bun.file('src-tauri/tauri.conf.json').json();

const appImage = `${productName}_${version}_amd64.AppImage`;
const deb = `${productName}_${version}_amd64.deb`;
const app = `${productName}_${version}_universal.app.tar.gz`;
const dmg = `${productName}_${version}_universal.dmg`;
const SIGNED = [appImage, deb, app];
const EXPECTED = ['latest.json', dmg, ...SIGNED, ...SIGNED.map((name) => `${name}.sig`)];
// Each latest.json key the updater may look up → the bundle it must download.
const PLATFORMS: Record<string, string> = {
  'linux-x86_64': appImage,
  'linux-x86_64-appimage': appImage,
  'linux-x86_64-deb': deb,
  'darwin-aarch64': app,
  'darwin-x86_64': app,
  'darwin-universal': app,
  'darwin-aarch64-app': app,
  'darwin-x86_64-app': app,
  'darwin-universal-app': app
};

const release: Release = JSON.parse(
  await $`gh api ${`repos/{owner}/{repo}/releases/${releaseId}`}`.text()
);
const problems: string[] = [];
const downloads = new Map<number, Promise<string>>();
if (release.tag_name !== `v${version}`) {
  problems.push(`release is tagged ${release.tag_name}, the checkout is v${version}`);
}

const assets = new Map(
  release.assets.filter((asset) => asset.state === 'uploaded').map((asset) => [asset.name, asset])
);
for (const name of EXPECTED) {
  if (!assets.has(name)) problems.push(`missing asset ${name}`);
}

const manifestAsset = assets.get('latest.json');
if (manifestAsset) {
  const manifest: Manifest = JSON.parse(await download(manifestAsset));
  if (manifest.version !== version) {
    problems.push(`latest.json is for version ${manifest.version}, expected ${version}`);
  }
  for (const [platform, bundle] of Object.entries(PLATFORMS)) {
    const entry = manifest.platforms?.[platform];
    const asset = assets.get(bundle);
    const sig = assets.get(`${bundle}.sig`);
    if (!entry) {
      problems.push(`latest.json has no ${platform} entry`);
    } else if (asset && !entry.url?.endsWith(`/releases/assets/${asset.id}`)) {
      problems.push(`latest.json ${platform} points at ${entry.url}, not ${bundle}`);
    } else if (sig && entry.signature?.trim() !== (await download(sig)).trim()) {
      problems.push(`latest.json ${platform} signature does not match ${bundle}.sig`);
    }
  }
}

if (problems.length) {
  for (const problem of problems) console.error(`check-release: ${problem}`);
  process.exit(1);
}
console.log(`Release ${release.tag_name} has every platform's assets and a complete latest.json`);

// Several platforms share one bundle, so each asset is fetched once.
function download(asset: Asset): Promise<string> {
  const existing = downloads.get(asset.id);
  if (existing) return existing;
  const path = `repos/{owner}/{repo}/releases/assets/${asset.id}`;
  const text = $`gh api -H ${'Accept: application/octet-stream'} ${path}`.text();
  downloads.set(asset.id, text);
  return text;
}

function fail(message: string): never {
  console.error(`check-release: ${message}`);
  process.exit(1);
}
