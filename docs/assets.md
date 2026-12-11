# Assets, cookies, and Studio image reads

This page covers where `r-interface` loads textures, fonts, and thumbnails from, how authentication works for private assets (an Open Cloud API key, a cookie, Roblox Studio's signed-in account, or an account broker), and how to read private game images directly from an open Roblox Studio.

## Asset sources and caching

- **Built-in assets (`rbxasset://`):** Loaded from your local Roblox Studio installation (override with `R_INTERFACE_ROBLOX_CONTENT`). Like a Roblox client, `r-interface` draws a texture's `@2x` file at device scales from 1.5 and its `@3x` file from 2.5 when they exist (the scale rounded, halves up), and the plain file below 1.5.
- **Uploaded assets (`rbxassetid://`):** Downloaded by `r-interface` (`native/src/download.rs`) from Roblox asset delivery and cached in `<state dir>/assets/<id>.<ext>` alongside a download record. The public route is tried first; for an asset that it refuses as private (401 or 403), the [Open Cloud API key](#open-cloud-api-key) comes next, then the [cookie](#roblox-cookie-roblosecurity) (its last source [Roblox Studio's account](#roblox-studios-account), when switched on) or [broker](#an-account-broker-instead-of-the-cookie). Files without a valid record are re-downloaded before use. Pass `--offline` to disable network access. Never drop placeholder files into the cache; use `file://` URIs for local images instead.
- **Thumbnails (`rbxthumb://`):** Fetched as WebP from Roblox's thumbnail service (matching Studio), decoded, and cached as PNG.
- **CLI helpers:** `r-interface assets fetch <uri>...` (`--offline`, `--json`) resolves and caches URIs using the exact render path; `r-interface assets account` reports which credentials are active (`api key, then cookie`, `broker`, `studio (Windows Credential Manager)`, `none`...; `--json`: `{"access": "broker" | "cookie" | null, "apiKey": true | false, "source": "broker" | "cookie" | "studio (<store>)" | null, "studio": "<Roblox Studio's account: off, not found, found or unreadable>"}`), never their values.

### Pinned versions

Roblox saves an asset pinned to one of its versions as `rbxassetid://N&version=V`. `r-interface` loads that version, as a Roblox client does: it asks asset delivery for `assetId/N/version/V` (also on Open Cloud's route with the API key, and as `"version": V` in a batch request) and caches it apart from the latest version, as `<state dir>/assets/N-vV.<ext>`. Images, cloud fonts and font families read it alike, and an image read from Studio is read at that version. Every request is built from the two numbers alone.

The text after the `&` is read the way a Roblox client reads it (measured on Studio 0.747's client, with a mesh and an image whose only version is 1, so a version that is read loads at 1 and fails at 2):

- The `version` key matches in any case. Its value is form-decoded (`+` is a space, then `%xx` escapes) and trimmed, then read as an integer: an optional sign, then decimal digits (leading zeros allowed, `08` is 8) or `0x` and hex digits, within a signed 64-bit integer.
- A version that is empty, not an integer (`abc`, `2.0`, `2/`), 0 or negative loads the latest version.
- Repeated `version` keys are read in order, each integer replacing the one before, until the first value that is not an integer: `&version=2&version=abc&version=1` loads version 2, `&version=abc&version=2` the latest.
- Other keys are ignored, except a lowercase `id=M`, which loads asset M, and `assetversionid` (any case), which names an asset version by its own id: `r-interface` does not fetch those, and says so.
- `http://www.roblox.com/asset/?id=N&version=V` reads its `version` key the same way.

A client loads nothing for some spellings, and neither does `r-interface`, which gives the reason in the missing image's diagnostic: `rbxassetid://N?version=V`, a `/` or `%` right after the id (`rbxassetid://N/`, `rbxassetid://N/&version=1`, `rbxassetid://N%26version=1`), a `#` anywhere, an upper-case scheme (`RBXASSETID://N`) and white space before the scheme. `rbxassetid://N` followed by other text still loads asset N.

### Open Cloud API key

An [Open Cloud API key](https://create.roblox.com/docs/cloud/auth/api-keys) with asset read access is the narrowest way to download private assets: it can read assets and nothing else about the account. Configure it from one of:
1. The `ROBLOX_ASSET_DELIVERY_API_KEY` environment variable
2. A `ROBLOX_ASSET_DELIVERY_API_KEY=...` line in the file named by `R_INTERFACE_COOKIE_ENV` (written like the cookie there: quotes and `#` comments work)

A source checkout's `.env` is not read for the key. A value with a space, a control character, or a character outside ASCII is not used (`r-interface doctor` says so, without the value).

- **Where it goes:** only in the `x-api-key` header, only over HTTPS to `https://apis.roblox.com/asset-delivery-api/v1/assetId/<id>`, and only after the public route answered 401 or 403. Its answer's CDN location is downloaded without it, and a redirect is never followed with it.
- **Order:** before the cookie or broker. If Open Cloud also refuses the asset, the cookie or broker is asked next, and the error lists each answer.
- **One request per asset:** Open Cloud has no batch route. With a key, the batch lookup goes without the cookie, so every private asset is asked with the key first.
- **Rate limit** (1000 requests a minute per key owner): a `429` waits for its `Retry-After` (else `x-ratelimit-reset`, else 1, 2, 4, 8 s) and retries, up to 5 requests per asset. An answer whose `x-ratelimit-remaining` is 0 holds every request with the key until `x-ratelimit-reset`. No single wait is longer than a minute.
- **Kept private:** never printed, logged, cached, or written to file names, records, recordings or `r-interface debug-report` (which also replaces it with `<api key>`, should it ever reach a message). `r-interface` takes the variable out of its own environment at startup, so no child process inherits it: not the ViewportFrame worker, git, ffmpeg, Node, or a process the engine starts. Its own render processes (batch jobs, `debug-report` and `sweep` renders) get it back. The Node CLI strips it from every child that doesn't download (`withoutCookie`).

### Roblox cookie (`.ROBLOSECURITY`)

For assets that Roblox's public asset delivery rejects, configure a `.ROBLOSECURITY` cookie from one of:
1. `ROBLOX_ASSET_DELIVERY_COOKIE` or `ROBLOSECURITY` environment variables
2. The file named by `R_INTERFACE_COOKIE_ENV`
3. `.env` in a source checkout (copy `.env.example`; **release binaries never read `.env`**)
4. Only with `R_OBJECT_STUDIO_COOKIE=1` and none of the above: [Roblox Studio's signed-in account](#roblox-studios-account)

The cookie is sent exclusively to `https://assetdelivery.roblox.com`, never logged or cached, and stripped from child processes that don't download assets. With an [Open Cloud API key](#open-cloud-api-key) configured, the key is asked first and the cookie only for what the key can't read. Use a dedicated account ([SECURITY.md](../SECURITY.md)), the narrower API key, or an [account broker](#an-account-broker-instead-of-the-cookie) so no developer holds the cookie.


### Roblox Studio's account

With `R_OBJECT_STUDIO_COOKIE=1`, `r-interface` uses the account signed in to Roblox Studio on this machine when no other account is configured: no broker and no cookie in the sources above. It is off by default, and any value other than `1` leaves it off. r-object reads the same variable, so one setting covers both, the ViewportFrames it draws for `r-interface` included.

`r-interface` reads that account's `.ROBLOSECURITY` cookie from where Studio keeps it:
- **Windows:** Windows Credential Manager, in the generic credentials Studio writes under `https://www.roblox.com:RobloxStudioAuth` (the signed-in account's user id, then that account's cookie). Older Studio builds kept it in the registry (`HKCU\Software\Roblox\RobloxStudioBrowser\roblox.com`), which is read when the Credential Manager has none.
- **macOS:** Studio's cookie file, `~/Library/HTTPStorages/com.Roblox.RobloxStudio.binarycookies`.
- **Other platforms:** not available.

From there it is handled like the cookie: sent only to `https://assetdelivery.roblox.com`, never printed, logged, or cached. `r-interface assets account` names it (`studio (Windows Credential Manager)`), and its `--json` answer, `r-interface doctor` (`assetStudioCookie`) and `r-interface doctor` (`studioAccount`) give the source's status: `off (set R_OBJECT_STUDIO_COOKIE=1)`, `not found`, `found (<store>)` or `unreadable: <reason>`, never the value.

The switch goes where the cookie's variables go: the render service, the ViewportFrame worker and `r-interface`'s own render processes keep it and read the account themselves, while the Node CLI and `r-interface` strip it from every child that doesn't download (`withoutCookie`). The cookie never leaves the process that read it.

The cookie is your own account, with all its access: turn this on only on a machine you alone use, and prefer an [Open Cloud API key](#open-cloud-api-key) where one is enough.

## An account broker instead of the cookie

Teams sharing a single asset account can run an account broker that holds the Roblox session and proxies authenticated asset-delivery calls using personal bearer tokens. Whenever broker credentials are configured, `r-interface` ignores any local cookie. An Open Cloud API key, when configured, is still asked before the broker.

Lookup priority:

| Priority | Source | Format |
|---|---|---|
| 1 | `ROBLOX_BROKER_URL` + `ROBLOX_BROKER_TOKEN` | Environment variables |
| 2 | `ROBLOX_BROKER_CREDENTIALS` | Path to JSON file `{ "url": "https://...", "token": "..." }` (extra keys ignored) |
| 3 | `~/.config/roblox-broker/credentials.json` | Default JSON file under your user profile |

**Broker behavior:**
- Authenticated requests for `https://assetdelivery.roblox.com/<route>` (`GET /v1/assetId/<id>` and `POST /v1/assets/batch`) go to `<url>/rbx/assetdelivery.roblox.com/<route>` with `Authorization: Bearer <token>`. The broker attaches the Roblox cookie and handles CSRF challenges.
- Unauthenticated initial attempts, CDN asset downloads, and thumbnails still go directly to Roblox without the bearer token. The token is sent only to the broker, never across redirects, never logged or cached, and stripped from non-downloading child processes.
- URLs must use `https://`, or `http://` only for `127.0.0.1` / `localhost`. Other URLs are rejected without falling back to a cookie.
- Broker-generated errors (`X-Broker-Error` header + JSON `message`) surface directly in asset diagnostics.
- `r-interface doctor` reports active auth (`assetCookie`) as broker, cookie, Roblox Studio's account, or none, the Open Cloud API key (`assetApiKey`) as configured or not, and [Roblox Studio's account](#roblox-studios-account) (`assetStudioCookie`) as off, not found, found or unreadable.

## Images from Studio

When a Studio MCP bridge is configured and asset delivery refuses a private `rbxassetid://` image, `r-interface` can read the pixels straight out of an open Roblox Studio, without a Roblox cookie.

- `r-interface` invokes `node cli/studio-images.mjs store` from a source checkout (release binaries need `R_INTERFACE_ASSET_REPO` set to a checkout with `npm install` run).
- Studio opens images in batches of 12 via `AssetService:CreateEditableImageAsync`, returns zstd-compressed pixels (~2 MB per batch), and `r-interface` caches them losslessly as `<state dir>/assets/<id>.png` (`"source": "studio"`). Later renders read from cache without touching Studio; `--offline` never queries Studio.
- **Security:** `R_INTERFACE_STUDIO_MCP_URL` must target loopback (`127.0.0.0/8`, `::1`, or `localhost`), redirects are rejected, and the Luau snippet is strictly read-only.
- Studio can only load assets owned by the open place's creator. If Studio also lacks permission, diagnostics show both asset delivery's error and Studio's reason.

| Variable | Description |
|---|---|
| `R_INTERFACE_STUDIO_MCP_PORT` | Local TCP MCP bridge port used by `r-interface compare` ([studio.md](studio.md)) |
| `R_INTERFACE_STUDIO_MCP_URL` | Local HTTP bridge URL (e.g., `http://127.0.0.1:58741`). Probes `GET /health` to auto-detect `robloxstudio-mcp` 3 (uses `R_INTERFACE_STUDIO_MCP_TOKEN`) vs. `--http-only` (`GET /instances` + `POST /mcp/execute_luau`). |
| `R_INTERFACE_STUDIO_MCP_TOKEN` | Auth token for `robloxstudio-mcp` 3 (`ROBLOX_STUDIO_AUTH_TOKEN` or token file content). Sent only in `X-MCP-Auth` to the loopback bridge; never logged or cached. |
| `R_INTERFACE_STUDIO` | Target Studio ID or window title substring (default: checks each edit session in turn). |
| `R_INTERFACE_STUDIO_IMAGES=0` | Disable Studio image fallback even when a bridge is configured. |


### Pre-warming the cache (`r-interface assets warm`)

`r-interface assets warm` scans the open Studio place for every GUI image (`Image`, `HoverImage`, `PressedImage` on `ImageLabel`/`ImageButton`, and `ScrollingFrame` bar images), downloads public ones via asset delivery, and reads private ones from Studio. Subsequent renders run offline with zero Studio queries. Pass `--refresh` to re-read images previously cached from Studio.

For 3D `ViewportFrame` assets and rendering, see [viewports.md](viewports.md).
