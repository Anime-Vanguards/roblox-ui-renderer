# Security policy

## Reporting a vulnerability

Report security vulnerabilities privately through GitHub's **Security** tab by selecting **Report a vulnerability** ([direct link](https://github.com/Anime-Vanguards/roblox-ui-renderer/security/advisories/new)). Only maintainers can view advisories.

Do not open public issues, pull requests, or discussions for security problems.

Include what you found, steps to reproduce, the commit hash tested, and potential impact. A maintainer will reply within a week and keep you updated until resolved. We will credit you in the advisory unless you prefer to stay anonymous.

## Supported versions

Only the latest commit on `main` receives security fixes. There are no release branches.

## Scope

**In scope:** Code, build scripts, and CI workflows in this repository, including:
- Crafted models, places, scripts, or meshes causing arbitrary code execution, writes outside the output folder, or unintended file reads.
- Cross-site or remote access to the local render service or preview servers.
- Credential or token leakage.

**Out of scope:** The Roblox platform, Roblox accounts or games, and already-public third-party dependency vulnerabilities (report those upstream).

## Credentials

- **Roblox cookie (`.ROBLOSECURITY`):** Used only for `rbxassetid://` assets that public asset delivery refuses. Read solely from `.env` in a source checkout (release binaries never read `.env`), `ROBLOX_ASSET_DELIVERY_COOKIE`, `ROBLOSECURITY`, or the file named by `R_INTERFACE_COOKIE_ENV`, or, only with `R_OBJECT_STUDIO_COOKIE=1` and none of those set, from where Roblox Studio keeps its signed-in account's cookie (Windows Credential Manager, or the registry key of older Studio builds; Studio's cookie file on macOS; [docs/assets.md](docs/assets.md#roblox-studios-account)). Sent exclusively to `https://assetdelivery.roblox.com`, never printed, logged, or cached, and stripped from child processes that don't download assets (builds, git, PowerShell, ffmpeg, browsers), as is the `R_OBJECT_STUDIO_COOKIE` switch; Studio's cookie never leaves the process that read it. Use a dedicated throwaway account; Studio's account is your own, so turn on `R_OBJECT_STUDIO_COOKIE` only on a machine you alone use.
- **Open Cloud API key:** The narrowest credential for private assets ([docs/assets.md](docs/assets.md#open-cloud-api-key)). Read from `ROBLOX_ASSET_DELIVERY_API_KEY` or the file named by `R_INTERFACE_COOKIE_ENV`. Sent only in the `x-api-key` header, only over HTTPS to `https://apis.roblox.com/asset-delivery-api/v1/assetId/<id>`, only after public asset delivery refused the asset, and before the cookie or broker. Never sent across redirects, printed, logged, or cached. `r-interface` takes it out of its environment at startup so no child process inherits it; only its own render processes get it back.
- **Account broker:** Keeps cookies off local machines by proxying asset delivery via personal bearer tokens ([docs/assets.md](docs/assets.md#an-account-broker-instead-of-the-cookie)). Read from `ROBLOX_BROKER_URL` + `ROBLOX_BROKER_TOKEN`, `ROBLOX_BROKER_CREDENTIALS`, or `~/.config/roblox-broker/credentials.json`. When configured, no cookie is sent; the bearer token is sent only to the broker over HTTPS (or HTTP to `127.0.0.1`/`localhost`), never across redirects, never logged or cached, and stripped from non-downloading child processes.
- **Studio MCP bridge token:** When reading private images from Studio via `robloxstudio-mcp` 3 ([docs/assets.md](docs/assets.md#images-from-studio)), the auth token is read exclusively from `R_INTERFACE_STUDIO_MCP_TOKEN`, sent only to the loopback bridge URL in `R_INTERFACE_STUDIO_MCP_URL`, and never printed, logged, or cached.

## Local services

- **Render service (`r-interface serve`) and sim capture service (`cli/sim.mjs serve`):** Bind to `127.0.0.1` only. Every request needs `X-R-Interface: 1` and a local `Host`, which block cross-site browser requests. It also needs an `X-R-Interface-Token` proof made from this account's service token, which only this account can read (`<state dir>/services/service.token`; the sim service's is beside its record in the temp folder and is made again each time it starts). The token keeps out other programs and accounts that can reach the port but cannot read the file. A request without them is refused before any of its body is read. The proof is an HMAC of the service's port and nonce, so it is good for that one service and the token itself is never sent ([docs/live-preview.md](docs/live-preview.md#render-service-http-api)). Renders and sim jobs read and write local files, and a sim job names the executable it starts. A program running as your own account can read the token, so it can still use these services, just as it can use your files directly.

Never paste a cookie, token, or key into an issue, PR, or log. If you accidentally expose a `.ROBLOSECURITY` cookie, immediately sign out of all sessions in your Roblox account settings to invalidate it, then let us know so we can remove the post. If you expose an Open Cloud API key, delete or regenerate it on the Creator Dashboard.
