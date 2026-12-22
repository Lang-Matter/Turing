# Private in-sync mirrors and submodules

The umbrella repository `Agentic-Resources/oh-my-opencode` carries four private mirrors as top-level git submodules. Each mirror has its own `.github/workflows/sync-upstream.yml` that periodically fetches the public upstream and rebases/commits the sync workflow on top.

| Submodule path | Private mirror | Upstream (configured as remote `upstream` in the clone) | Branch | Notes |
| --- | --- | --- | --- | --- |
| `oh-my-openagent/` | `Agentic-Resources/oh-my-openagent` | `code-yeongyu/oh-my-openagent` | `dev` | OmO 5.0: OmO. Full history + one sync-workflow commit. |
| `oh-my-openagent-pi/` | `Agentic-Resources/oh-my-openagent-pi` | `code-yeongyu/senpi` | `main` | Oh My OpenAgent Pi (senpi, the pi-mono fork that powers OmO 5.0). |
| `omo-desktop/` | `Agentic-Resources/omo-desktop` | closed-source distribution; tracks release feed | `main` | Mirrors the shipped OmO Desktop 0.0.71 metadata, installed app manifest, feature inventory and release feed snapshot that could be observed from the installed distribution. |
| `opencode/` | `Agentic-Resources/opencode` | `anomalyco/opencode` | `dev` | OpenCode Desktop (Rune, Rust) + OpenCode TUI (`packages/cli-rs`, `packages/tui`). |

## Git remotes in every mirror clone

```text
origin   https://github.com/Agentic-Resources/<mirror>.git   (private in-sync fork)
upstream https://github.com/<public-upstream>.git             (source of truth; public)
```

`omo-desktop` has no git upstream because the OmO Desktop application source is not published; its sync workflow refreshes `release-feed.json` / `release-feed-raw.html` from https://get.omo.dev/desktop/stable/ and `upstream.json` records the installed version and commit stamps.

## Keeping the umbrella in sync

```bash
./scripts/sync-upstreams.sh
git add .gitmodules oh-my-openagent oh-my-openagent-pi omo-desktop opencode
git commit -m "chore: sync submodule pointers"
```

`scripts/sync-upstreams.sh` fetches `origin` and `upstream`, fast-forwards or rebases the submodule branch, and updates the umbrella index gitlink to the new HEAD.

## Why mirrors instead of GitHub forks

GitHub forks of public repositories inherit public visibility, so private clones require creating private repositories and pushing the branches. The mirrors preserve full history for the three public upstreams; default branches match upstream (`dev` for oh-my-openagent and opencode, `main` for senpi). `omo-desktop` was created because the upstream repository is not accessible, so the distribution-observable state is mirrored instead.
