# Spendo

[lewisflames.github.io/spendo](https://lewisflames.github.io/spendo)

A local-first personal finance app for macOS and Linux. Your money lives in a single `.spendo` file on your own disk: no account, no cloud.

- Accounts, transactions and split entries
- Yearly budgets, cash flow and spending reports, and a balance sheet
- Investment portfolio with prices from Yahoo Finance, or entered by hand
- Statement reconciliation and scheduled transactions
- Import bank CSV statements, with rules that pick categories
- Automatic daily backups, plus a safety snapshot before every import or reset

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/overview-dark.png">
  <img alt="The Spendo overview: net worth, this month’s income and spending, and net worth over time" src="docs/screenshots/overview-light.png">
</picture>

## Screenshots

These show a made-up demo book.

<table>
  <tr>
    <td><picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/transactions-dark.png">
      <img alt="Transactions with an activity heatmap, payees and tags" src="docs/screenshots/transactions-light.png">
    </picture></td>
    <td><picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/spending-dark.png">
      <img alt="The spending report by category and month" src="docs/screenshots/spending-light.png">
    </picture></td>
  </tr>
  <tr>
    <td><picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/budgets-dark.png">
      <img alt="Yearly budgets with pacing per category" src="docs/screenshots/budgets-light.png">
    </picture></td>
    <td><picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/portfolio-dark.png">
      <img alt="The portfolio with performance and allocation" src="docs/screenshots/portfolio-light.png">
    </picture></td>
  </tr>
</table>

## Install

**macOS:** download `Spendo_<version>_universal.dmg` from the [latest release](https://github.com/lewisflames/spendo/releases/latest). The app is not notarized, so macOS blocks the first launch: try to open it once, then go to **System Settings → Privacy & Security** and click **Open Anyway** (the button stays for about an hour). After that it opens normally and updates itself from **About → Updates**.

**Linux:** download `Spendo_<version>_amd64.AppImage` from the [latest release](https://github.com/lewisflames/spendo/releases/latest), make it executable and run it. Like the Mac app, it updates itself.

```sh
chmod +x Spendo_*_amd64.AppImage && ./Spendo_*_amd64.AppImage
```

**Arch Linux:** install [`spendo-bin`](https://aur.archlinux.org/packages/spendo-bin) from the AUR (`yay -S spendo-bin`) and update it with your AUR helper.

Spendo asks GitHub for a newer release shortly after it starts and then once a day, and shows **Update available** in the sidebar when there is one. It never installs anything by itself, and **About → Updates** turns the check off.

## Getting started

1. Create a new book or open an existing `.spendo` file from the welcome screen. With the Mac app or the AUR package you can also double-click a `.spendo` file in Finder or your file manager.
2. Optionally bring in your history from a bank CSV via the book menu (or `Ctrl+K`).
3. Changes are saved as you go. Use **Save as…** in the book menu for a backup copy.
4. A deleted, edited or bulk-changed transaction can be undone from its notification, or with `Ctrl+Z` (`⌘Z`) outside a text field. Undo lasts until Spendo restarts or the book reloads, and refuses when what it would restore was changed since.

When something goes wrong, **About → Logs → Open logs folder** shows Spendo's log (startups, book upgrades, backups and errors, never amounts, payees or descriptions) to attach to a bug report.

### Keeping a book in a synced folder

Every save lands in the `.spendo` file itself, so a book can live in a Syncthing, Dropbox or iCloud folder. Two things to get right: ignore SQLite's temporary files, and open the book on one device at a time.

#### Ignore the temporary files

While Spendo writes, SQLite keeps short-lived files next to the book: tell the sync tool to ignore `*.spendo-journal`, `*.spendo-wal` and `*.spendo-shm`. With Syncthing, add these lines to the folder's `.stignore` (Spendo warns when the journal line is missing):

```
(?d)*.spendo-journal
(?d)*.spendo-wal
(?d)*.spendo-shm
```

Dropbox, iCloud and other tools have no ignore file Spendo can read, so check their settings yourself.

If the journal does sync, it can damage the book. While a save is in progress, `<book>.spendo-journal` holds the pages it is replacing. If the sync tool copies that journal to another device and the book file arrives separately, SQLite there treats it as an unfinished save and rolls the old pages back onto a file from a different version. At best the last change is lost; at worst the book is corrupted. Ignoring the journal keeps each save on the device that made it.

#### Open it on one device at a time

The sync tool can't merge two devices' changes, so one side is overwritten or ends up in a conflict copy. Spendo helps with that:

- While a book is open, each device keeps a small marker in a folder next to it (`.<book>.spendo-presence/`, one file per device, refreshed every couple of minutes).
- A second device that finds a recent marker opens the book read-only and names the device that has it, with a **Take over** button. The first device turns read-only when you next switch to it.
- Markers go away when you close the book or quit, and a crashed device's marker stops counting after ten minutes.

**Don't** let the sync tool ignore the presence folder: it only works when the markers sync. You can turn this off per book in **Settings → Book**.

## Development

You need [Bun](https://bun.sh), [Rust](https://rustup.rs) and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/).

```sh
bun install
bun run tauri:dev    # run the app
bun run check && bun run lint && bun run test
bun run screenshots  # regenerate docs/screenshots from the demo book
```

The frontend is SvelteKit with Tailwind; the backend is Rust over SQLite. The landing page lives in `site/` and deploys to GitHub Pages.

- [AGENTS.md](AGENTS.md): commands, conventions and the rules to keep
- [docs/architecture.md](docs/architecture.md): how the app-level features work
- [docs/domain.md](docs/domain.md): imports, reconciliation, prices, backups and reports
- [docs/frontend.md](docs/frontend.md): the shared layout and the larger screens
- [docs/testing.md](docs/testing.md): test suites and CI
- [docs/releasing.md](docs/releasing.md): cutting a release

## License

MIT. See [LICENSE.md](LICENSE.md).
