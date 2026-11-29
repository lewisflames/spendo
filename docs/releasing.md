# Releasing

First refresh the README and landing-page screenshots, and commit them if they changed:

```sh
bun run screenshots
git add docs/screenshots && git commit -m "docs: refresh screenshots"
```

Then one command cuts a release from an up-to-date, clean `main`:

```sh
bun run release patch    # or minor, major, or an exact version like 1.2.0
```

It bumps the version in `package.json` (the single source; `tauri.conf.json` points at it) and in `src-tauri/Cargo.toml`/`Cargo.lock`, commits `chore(release): vX.Y.Z`, tags `vX.Y.Z` and, after a prompt, pushes both. Follow the build with `gh run watch`.

The tag triggers `.github/workflows/release.yml`, which:

1. creates a draft GitHub release with notes grouped from the `feat`/`fix`/`perf` commits since the previous tag;
2. **waits for your approval**, then builds the universal macOS dmg (plus the `.app.tar.gz` updater artifact), the Linux AppImage (which self-updates) and the Linux deb, signs them, and uploads them into the draft with their signatures and the `latest.json` updater manifest;
3. checks that every platform's assets are there and `latest.json` points every platform at its bundle and signature (`scripts/check-release.ts`), then publishes the release;
4. **waits for your approval again**, then repackages the deb as `spendo-bin` and pushes it to the AUR.

### Approving a release

The signing and AUR keys are secrets of the `release` environment, so only the jobs that use them (the builds and the AUR push) can read them, and each one waits for a required reviewer. When the checks and the draft are done, the run shows **Review deployments**: open it from the run page, check that the tag and commit are the ones you pushed, tick `release` and choose **Approve and deploy**. Both builds wait together, so one approval starts both. The AUR job asks again once the release is published. An unapproved run sits in _Waiting_ (GitHub cancels it after 30 days), and **Reject** stops it without touching the draft.

The environment only accepts `v*` tags, and a tag ruleset (`protect-release-tags`) lets only repository admins create, move or delete them. A manual run (**Run workflow**) must therefore be started from the tag, not from `main`, and **Re-run failed jobs** asks for approval again.

If any build fails, the release stays a draft, which only collaborators see, so neither the updater nor the download page offers a half-finished release. Retry from the Actions tab (**Re-run failed jobs**) without a new tag: the builds upload into the same draft. A new run for the same version also reuses the draft, but refuses once that version has been published.

## One-time setup

The updater keypair signs every release. Losing the private key means installed apps can never update again, so back it up.

```sh
bun run tauri signer generate -- -w ~/.tauri/spendo.key
```

The public key is already in `src-tauri/tauri.conf.json` under `plugins.updater.pubkey`.

In **Settings → Environments**, create the `release` environment:

- **Required reviewers**: the maintainers who may ship (leave **Prevent self-review** off if you release alone);
- **Deployment branches and tags**: _Selected branches and tags_, with one tag rule `v*`.

In **Settings → Rules → Rulesets**, add a tag ruleset `protect-release-tags` targeting `v*` that restricts creations, updates and deletions and blocks force pushes, with the _Repository admin_ role allowed to bypass it (the release script pushes the tag as you).

Environment secrets of `release` (never repository secrets, which every job could read without approval):

| Secret                               | Value                                              |
| ------------------------------------ | -------------------------------------------------- |
| `TAURI_SIGNING_PRIVATE_KEY`          | contents of `~/.tauri/spendo.key` (the whole file) |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | private key password (omit if the key has none)    |
| `AUR_SSH_PRIVATE_KEY`                | SSH private key registered on your AUR account     |
| `AUR_USERNAME` / `AUR_EMAIL`         | AUR account name and commit email                  |

```sh
gh secret set TAURI_SIGNING_PRIVATE_KEY --env release < ~/.tauri/spendo.key
gh secret set AUR_SSH_PRIVATE_KEY --env release < ~/.ssh/aur  # the key on your AUR account
gh secret set AUR_USERNAME --env release
gh secret set AUR_EMAIL --env release
gh secret list --env release
```

Local release builds need the key in the environment too:

```sh
export TAURI_SIGNING_PRIVATE_KEY="$HOME/.tauri/spendo.key"
bun run tauri:build
```
