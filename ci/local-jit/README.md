# Local Windows JIT validation queue

This queue requests one native Windows validation job on the owner's ACER host. After the one-time host setup, agents use GitHub Integration only; do not use Desktop Commander or a local shell for routine dispatch or status inspection.

## Submit one request

1. Read the current commit SHA of the existing `integration/natural-terrain-vegetation-wip` branch using GitHub Integration. Use the branch's exact current head SHA, not a short SHA.
2. Generate a new, unique 12-character lowercase hexadecimal request ID. Never reuse an ID, including after failure or cancellation.
3. Create `ci/local-jit/requests/<request-id>.json` on the existing `main` branch using GitHub Integration. Start from `request-template.json`, fill the required fields below, and set status to `queued`.
4. Use a commit message containing `[skip ci]`, for example `chore(local-jit): queue <request-id> [skip ci]`.
5. Read the same request file for status and run_url. Inspect the linked GitHub Actions run and job logs through GitHub Integration.

Required fields:

- `schema_version`: integer `1`.
- `request_id`: same 12-character lowercase hexadecimal ID as the filename.
- `target_ref`: exactly `integration/natural-terrain-vegetation-wip`.
- `target_sha`: exact 40-character lowercase commit SHA currently at that WIP branch head.
- `status`: `queued`.
- `created_utc`: ISO-8601 UTC timestamp.

The broker polls the directory approximately every 30 seconds. It checks the request/commit author, exact current WIP head SHA, active workflow blob, owner-only workflow guard and empty runner inventory before registering the JIT runner. It creates one fresh repository-scoped Windows x64 JIT runner, executes one job, and cleans up the registration and temporary runner directory.

## Status and failure policy

The broker updates the request record to `running`, then `completed` or `failed`, with the Actions run ID/URL, conclusion and cleanup evidence when available. A manual cancellation may be represented as `cancel_requested`.

Never retry a failed or cancelled request ID. A retry is a new file with a new unique ID and the current exact WIP head SHA. Do not queue multiple runs concurrently; the broker processes one job at a time. Do not edit the workflow file or resource settings to bypass a failed validation gate.

The runner's Windows Job Object uses a 50% aggregate CPU hard cap (six logical CPU-equivalents on the current 12-logical-processor ACER) and a 1 GiB job-wide committed-memory cap. This is committed memory, not RSS. The workflow uses software Vulkan, so no 3 GiB hardware VRAM cap is claimed.

The visible interactive broker terminal must remain running while a job executes. Do not stop/restart the broker during an active run. The separate Ethos runner is out of scope and must remain untouched.
