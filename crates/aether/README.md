# Aether

Skyra's bot process, written in Rust.

| Variable        |                                                                                                                                                         |
| --------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `DISCORD_TOKEN` | Required.                                                                                                                                               |
| `DATABASE_URL`  | Required. A PostgreSQL 15 database of its own, see below.                                                                                               |
| `SNAPSHOT_PATH` | Where a stopping process leaves its gateway sessions and server data for the next one, to not miss events. It has no members, voice states or messages. |
| `API_ADDRESS`   | The address and port of the API for the website, such as `127.0.0.1:8283`. Without it, there is none. It must not be reachable from outside.            |
| `API_SECRET`    | Required with `API_ADDRESS`. At least 32 characters, the same as the website's `SKYRA_API_SECRET`.                                                      |

Run `aether migrate` once before the first start and after an update that changes the database. Aether refuses to start until then.

Run `aether register <application ID>` to tell Discord about the commands, once and after an update that changes them. It replaces every command that the application has, so don't run it for Skyra or Skyra Beta while the TypeScript bot runs on them.

## It needs a database of its own

Aether uses the same tables as the TypeScript bot, so it can take over that bot's database once the bot has stopped for good. **They must never use one database at the same time.** Each remembers settings, case numbers and scheduled tasks, so they would undo each other's changes, fail to create cases, and end the same punishment twice. Nothing in the database tells them apart, so Aether cannot detect this.

Two Aether processes cannot share a database either.
