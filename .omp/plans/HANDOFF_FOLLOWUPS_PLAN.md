# Handoff follow-ups: iOS skip, AGENTS.md process update, FallbackImage fix

## Context

`origin/docs/handoff-status` (commit `352f4c8e`) adds only `status.md`, a handoff written after upstream sync PR #34 (`e8f03d27` on `main`). The maintainer chose these actions:
- Skip the never-scheduled `iOS Playback Intent Tests` job on the fork.
- Change `AGENTS.md` so a change does not need to start from a GitHub Issue. Issues are disabled on `brdweb/PinePods-extra`.
- Fix the `FallbackImage` stale-`has_error` bug in the fork and add a regression test.
- Delete the `docs/handoff-status` branch.
- Group related items into PRs, then squash-merge each PR yourself once CI is green. The maintainer has explicitly approved these merges and the branch deletion, as `AGENTS.md` requires.

These handoff items need no work:
- Item 2, stale mobile l10n, is already fixed on `main`. For en, de and it, all 275 ARB keys have getters in `mobile/lib/l10n/app_localizations_*.dart`.
- Item 3's other entries are deliberate upstream changes.

Machine state differs from `status.md`. This is NixOS with no `cargo`, `rustup`, `wasm-pack` or Flutter on PATH, and `web/target` and `rust-api/target` are gone. Docker 29.9.2 works and `python3` and `node` exist. All Rust checks therefore run in a container (see Verification). Nothing is installed on the host.

Every `gh` command passes `--repo brdweb/PinePods-extra`. Commits use Conventional Commits and carry no `Co-Authored-By` or AI-attribution trailer. PR bodies carry no AI attribution either.

## Approach

PR A and PR B are independent: they touch different files and the required checks have `strict: false`. Run them in parallel. PR A is trivial, so the orchestrator does it inline in a separate worktree. PR B goes to one `task` subagent working in the main worktree. Step 3 runs after both have merged.

### Step 1 — PR A (orchestrator, inline): `chore: skip the iOS job on the fork and drop the Issue requirement`

Worktree: `git fetch origin && git worktree add /tmp/pinepods-housekeeping -b chore/fork-housekeeping origin/main`. Do not put it under `/home/hermes/AI`, where it would look like a portfolio project.

1. `.github/workflows/ios-playback-intent-tests.yml`: under `jobs.test`, add `if: github.repository == 'madeofpendletonwool/PinePods'` as the line just before `runs-on: macos-latest`. Change nothing else. The job keeps running upstream and reports "skipped" on the fork.
2. `AGENTS.md`. Make exactly these edits and no others. Re-read the file first; the line numbers are hints.
   - Definition of done, line 92. Replace `- Start from a GitHub Issue that states the goal, non-goals, acceptance criteria, and how to prove them.` with `- A change may start from a GitHub Issue, but does not have to. The Issue, or the PR body when there is no Issue, states the goal, non-goals, acceptance criteria, and how to prove them.`
   - Definition of done, line 96. Replace `- The PR links the Issue and states what was not done.` with `- The PR links the Issue, if there is one, and states what was not done.`
   - Boundaries, line 101. Change the ending `unless the Issue asks.` to `unless the Issue or the maintainer asks.`
   - Commands: insert a new paragraph after the mobile release paragraph (line 88, `Tag and release workflows, not pull requests, run ...`). Text: `**iOS tests.** \`.github/workflows/ios-playback-intent-tests.yml\` runs \`swift test --package-path mobile/ios/PlaybackSupport\` on macOS, only in \`madeofpendletonwool/PinePods\`. The fork gets no hosted macOS runner, so the job reports skipped here.`
   - Commits and PRs: insert a new paragraph after the Conventional Commits paragraph. Text: `Pass \`--repo brdweb/PinePods-extra\` to every \`gh\` command so nothing targets upstream. Upstream syncs: fetch \`upstream\` (\`madeofpendletonwool/PinePods\`), branch \`sync/upstream-YYYY-MM-DD\`, \`git merge upstream/main\`, resolve, run the pull-request commands for every surface the merge touches, and open \`chore: sync with upstream PinePods main\` against the fork's \`main\`. Merge it with a merge commit, not a squash, so upstream history stays reachable.` This keeps the only durable content of `status.md`, whose branch Step 3 deletes.
   - Review and merge policy. Replace `- Squash merge. Commits carry no Co-Authored-By or other AI co-author trailers.` with `- Squash merge, except upstream syncs, which use a merge commit. Commits carry no Co-Authored-By or other AI co-author trailers.`
   - Leave everything else alone. That includes `The maintainer merges.` and the branch-deletion rule: this session's merges and deletion rest on the maintainer's explicit approval, not on a rule change.
3. Commit with subject `chore: skip the iOS job on the fork and drop the Issue requirement`. Push, then `gh pr create --repo brdweb/PinePods-extra --base main --head chore/fork-housekeeping`, using the same title. PR body sections:
   - **Goal:** the two changes above, with the reason for each. The iOS job was cancelled at 15m2s with no runner on all 7 fork runs, including `macos-15` in #35. Issues are disabled on the fork.
   - **Acceptance:** the iOS check shows "skipped" on this PR, and `AGENTS.md` no longer requires an Issue.
   - **Proof:** CI results, and the `git diff` stat.
   - **Not done:** account-level macOS runner settings are not investigated, and the `ci/pin-macos-runner` branch is left alone.
4. Remove the worktree with `git worktree remove /tmp/pinepods-housekeeping` once the PR has merged (Step 4).

### Step 2 — PR B (one `task` subagent, edit only): `fix(web): retry the image proxy after FallbackImage's src changes`

Orchestrator first: from `/home/hermes/AI/pinepods-extra`, `git switch -c fix/fallback-image-src-change origin/main`. Then dispatch the subagent with this full spec. Tell it to edit only, run no build, test, lint or formatter, and not commit.

Target file: `web/src/components/gen_components.rs`, the `fallback_image` function component (about lines 43-130).

Bug: `has_error` (`use_state(|| false)`, line 46) is set to `true` on the first `onerror` and never reset. The `use_effect_with(props_src, ...)` at lines 63-76 resets `image_src` when `props.src` changes, but not `has_error`. Once one image has failed, the next `src`'s first error skips the `/api/proxy/image` retry and goes straight to `fallback`.

Change:
1. Delete the `has_error` state and every use of it. The "which stage are we in" answer comes from comparing `image_src` to known values, so no flag can go stale.
2. Add a private pure function above `fallback_image`. No equivalent exists in the file:
   ```rust
   /// What the image shows after `current` fails to load: the proxied copy of `src`
   /// first, then `fallback`. `None` once the fallback itself has failed.
   fn src_after_load_error<'a>(current: &str, src: &str, proxied: &'a str, fallback: &'a str) -> Option<&'a str> {
       if current == fallback {
           None
       } else if current == src {
           Some(proxied)
       } else {
           Some(fallback)
       }
   }
   ```
   The `current == fallback` check must come first. Otherwise `src == fallback` with a broken fallback would loop fallback → proxy → fallback. An empty `src` already starts at `fallback`, so it returns `None`.
3. Rewrite `on_error`. Clone `image_src`, `proxied_url`, `fallback` and `props.src` (as `src`) into the closure. In `Callback::from(move |_: Event| { ... })`, call `src_after_load_error(&image_src, &src, &proxied_url, &fallback)`. On `Some(next)`, if `next == proxied_url`, keep the existing `web_sys::console::log_1(&format!("Image load failed, switching to proxy: {}", proxied_url).into());` line with its text byte-for-byte unchanged, so the i18n diff check does not see a new string. Then call `image_src.set(next.to_string())`. On `None`, do nothing.
4. Leave the `use_effect_with(props_src, ...)` block, the `proxied_url` computation and the `html!` unchanged.
5. At the end of the file, add a `#[cfg(test)] mod tests` following `web/src/requests/music_assistant.rs:1024-1029`: `use super::*;`, `use wasm_bindgen_test::wasm_bindgen_test;`, `#[wasm_bindgen_test]` on each test. Do not add `wasm_bindgen_test_configure!`; it already lives in `web/src/tests/mod.rs`. Tests, with `F = DEFAULT_PODCAST_ART`:
   - `fallback_image_retries_the_proxy_after_src_changes`:
     - With `src = "https://a.example.invalid/1.jpg"` and its proxied URL `pa = "/api/proxy/image?url=a"`: `src_after_load_error(src, src, pa, F) == Some(pa)`, then `src_after_load_error(pa, src, pa, F) == Some(F)`.
     - Then for `src2 = "https://b.example.invalid/2.jpg"` and `pb = "/api/proxy/image?url=b"`: `src_after_load_error(src2, src2, pb, F) == Some(pb)`. This is the regression. Before the fix, `has_error` was still `true` at this point and the component showed `F`.
   - `fallback_image_stops_once_the_fallback_fails`: `src_after_load_error(F, "https://a.example.invalid/1.jpg", "/api/proxy/image?url=a", F) == None`, `src_after_load_error(F, F, "/api/proxy/image?url=x", F) == None` (no loop when `src` is the fallback), and `src_after_load_error(F, "", F, F) == None` (empty `src`).

Acceptance for the subagent: `has_error` no longer appears in the file, the three-branch function and the two tests exist as specified, and the `console::log_1` line is unchanged.

Orchestrator after the subagent returns:
1. Run the Verification web commands.
2. `git diff origin/main...` for this branch is about 60 lines, inside the 400-line PR limit.
3. Commit with subject `fix(web): retry the image proxy after FallbackImage's src changes`. Push, then open the PR the same way as Step 1. Body:
   - **Goal:** the bug and the fix.
   - **Acceptance and proof:** the two tests, with pasted `wasm-pack test` output and the i18n script output.
   - **Not done:**
     - No screenshot: the behavior needs one image host to fail and then a `src` change, which a static screenshot cannot show.
     - The `docker build` job is left to CI.
     - No upstream issue or PR; the maintainer will file it.

If a gate fails, dispatch a corrective `task` that names the failing output. Do not fix it inline.

### Step 3 — Delete the handoff branch (after Steps 1 and 2 have merged)

Run `git push origin --delete docs/handoff-status`, then `git fetch --prune origin`. The only lasting content of `status.md` is the remotes and sync procedure, now in `AGENTS.md` (Step 1). Its "Local environment" section no longer matches this machine, so it is not kept.

### Step 4 — Merge gate for each PR (run per PR, in either order)

1. Wait for checks: `gh pr checks <N> --repo brdweb/PinePods-extra --watch`. Every check must pass or be skipped. Required checks are `frontend-tests`, `test-mysql-compatibility` and `test-postgresql-compatibility`. On PR A, `iOS Playback Intent Tests` must show **skipped**. If it shows queued or running, the `if:` is wrong: fix it and push again.
2. Wait for Codex: poll `gh api repos/brdweb/PinePods-extra/issues/<N>/comments --jq '.[] | select(.user.login=="chatgpt-codex-connector[bot]") | .created_at'` for up to 15 minutes. Earlier PRs got the comment within about one minute. If nothing comes, merge anyway and say so in the final report.
3. Check for unresolved threads: `gh api graphql -f query='query{repository(owner:"brdweb",name:"PinePods-extra"){pullRequest(number:<N>){reviewThreads(first:50){nodes{id isResolved comments(first:1){nodes{author{login} body path line}}}}}}}'`. If any thread has `isResolved: false`:
   - Dispatch a corrective `task` with the finding, re-verify, and push.
   - Resolve the thread with `gh api graphql -f query='mutation{resolveReviewThread(input:{threadId:"<id>"}){thread{isResolved}}}'`.
   - Go back to item 1.
4. Merge with `gh pr merge <N> --repo brdweb/PinePods-extra --squash`. The repo has `delete_branch_on_merge: true`, so the head branch goes automatically. Confirm with `gh pr view <N> --repo brdweb/PinePods-extra --json state,mergeCommit` (state `MERGED`). Then `git switch main && git pull --ff-only` in the main worktree.

## Critical files & anchors

- `web/src/components/gen_components.rs:43-130`: `fallback_image`, where `has_error` is removed and `src_after_load_error` is added.
- `web/src/requests/music_assistant.rs:1024-1029`: the test-module pattern to copy.
- `.github/workflows/ios-playback-intent-tests.yml:9-10`: the job that gets the `if:`.
- `AGENTS.md:88-127`: Definition of done, Boundaries, Commits and PRs, and the merge policy lines being edited.

## Verification

**PR B, local.** From `/home/hermes/AI/pinepods-extra`, run the CI `frontend-tests` command in a container. It caches the toolchain and target dir in named volumes so nothing root-owned lands in the tree:

```sh
docker run --rm -v "$PWD:/src" -w /src/web \
  -v pinepods-cargo:/root/.cargo -v pinepods-rustup:/root/.rustup -v pinepods-web-target:/target \
  -e CARGO_TARGET_DIR=/target node:22-bookworm bash -euc '
  [ -x /root/.cargo/bin/rustup ] || curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain 1.99
  . /root/.cargo/env
  rustup target add wasm32-unknown-unknown
  command -v wasm-pack >/dev/null || { curl -L --proto =https --tlsv1.2 -sSf https://raw.githubusercontent.com/cargo-bins/cargo-binstall/main/install-from-binstall-release.sh | bash; cargo binstall wasm-pack -y; }
  RUSTFLAGS="--cfg=web_sys_unstable_apis" wasm-pack test --node -- --features server_build'
```

- Expected: all tests pass, and the output lists `fallback_image_retries_the_proxy_after_src_changes` and `fallback_image_stops_once_the_fallback_fails`.
- If `--default-toolchain 1.99` is not installable, use `stable` and note it in the PR body.
- Fail-before proof: the test calls a function that did not exist before the fix, so it cannot run against the old code. The PR body explains it from the deleted code instead. In the old `on_error`, the branch `if !*has_error { image_src.set(proxied_url) }` is the only path to the proxy. `has_error` was set once and never cleared, so after a `src` change that path could not run and the first error set `fallback`. Do not run a revert experiment.
- After the run, `git status --short` must show only `web/src/components/gen_components.rs`.

**PR B, i18n** (repo root, host `python3`):

```sh
git diff origin/main...HEAD -- 'web/src/**/*.rs' | python3 .github/scripts/check_i18n.py --diff
git diff origin/main...HEAD -- 'web/src/**/*.rs' | python3 .github/scripts/check_i18n_coverage.py --diff
```

Both must exit 0. If `check_i18n.py` flags the console log line, the line was changed; restore it byte-for-byte.

**PR A.**
- There is nothing to build locally.
- `python3 -c 'import yaml,sys; yaml.safe_load(open(".github/workflows/ios-playback-intent-tests.yml"))'` must succeed. If PyYAML is missing, skip this check and rely on CI parsing the workflow.
- On the PR, the iOS check shows skipped.

**End state.**
- PRs A and B are `MERGED`. `origin/main` contains the `if:` line, the new `AGENTS.md` wording, and `src_after_load_error`.
- `git ls-remote --heads origin docs/handoff-status` returns nothing.
- The `/tmp/pinepods-housekeeping` worktree is removed.
- `docker volume rm pinepods-cargo pinepods-rustup pinepods-web-target` is run after the last merge to free disk.

## Assumptions & contingencies

- PR grouping: fork-only housekeeping (iOS skip and `AGENTS.md`) goes in one PR. The `FallbackImage` fix gets its own PR so it can later go upstream without the fork-only files.
- If CI fails on PR A or PR B for a reason unrelated to the diff, re-run it once with `gh run rerun <id> --failed --repo brdweb/PinePods-extra`. Examples: flaky Docker pull, a runner outage. If it fails again, stop before merging and report the failing job and log excerpt.
