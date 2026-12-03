# discord-log-pipe

Pipe stdin to a Discord webhook as colored `ansi` code blocks.

> **Slop disclaimer:** this repo is AI-generated slop, written by an AI agent at the account owner's request. It was tested only with the unit tests and a local mock webhook in this repo, plus one real request to discord.com with a fake webhook ID (to check TLS and the 404 path). It has not been run against a real Discord channel. Read the code before trusting it.

```
my-server 2>&1 | DISCORD_WEBHOOK_URL=https://discord.com/api/webhooks/... discord-log-pipe
```

Options: `--url URL`, `--interval SECS` (default 2), `--embeds`, `--tee`.

## Behavior

- **Send triggers:** a request goes out when the buffer is full, or `--interval` seconds after the first unsent line (whichever comes first). EOF flushes the rest.
- **Max chars per request:** blocks are filled to the exact limit, splitting long lines if needed. Message `content` allows 2000 chars, so a block carries 1988 chars of log (the ```` ```ansi ```` fence costs 12). With `--embeds`, a request also carries two embeds (4096 + 1904 chars, the 6000-char embed total limit), so ~7950 log chars per request. Whether Discord renders ANSI colors inside embeds is not verified here; the default is content only.
- **Rate limits:** reads `X-RateLimit-Remaining` / `X-RateLimit-Reset-After` and sleeps when the bucket is empty; on `429` waits `retry_after` and retries. 5xx and network errors retry with exponential backoff, then the batch is dropped with a message on stderr. Stdin keeps being read while sending, so nothing is lost while waiting.
- **ANSI:** Discord only supports bold (1), underline (4), foreground 30-37 and background 40-47. These pass through. Bright colors (90-97, 100-107) and 256/truecolor codes are mapped to the nearest of the 8 base colors. Everything else (cursor movement, erase, OSC titles/hyperlinks, italics, reverse, etc.) is dropped, as are control chars. Tabs become 4 spaces. For `\r` progress output only the last segment is kept. Color state is re-applied at the start of every block so it survives splits.
- **Safety:** any "```" in the logs is broken up with a zero-width space so it cannot close the block; mentions are disabled (`allowed_mentions.parse = []`).
- **TLS:** rustls with the operating system's certificate store (`rustls-native-certs`), no bundled roots.
- Lengths are counted in UTF-16 units to be safe with emoji.

## Build and test

```
cargo build --release
cargo test
```
