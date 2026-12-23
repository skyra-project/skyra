# Aether

Skyra's bot process, written in Rust.

| Variable                                |                                                                                                                                                                                                                                                                                            |
| --------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `DISCORD_TOKEN`                         | Required.                                                                                                                                                                                                                                                                                  |
| `DATABASE_URL`                          | Required. A PostgreSQL 15 database of its own, see below. Add `?sslmode=verify-full` when it is on another machine: the default also connects without TLS. If its certificate comes from an authority of your own, also add `&sslrootcert=` with the path to that authority's certificate. |
| `SNAPSHOT_PATH`                         | Where a stopping process leaves its gateway sessions and server data for the next one, to not miss events. It has no members, voice states or messages.                                                                                                                                    |
| `API_ADDRESS`                           | The address and port of the API for the website, such as `127.0.0.1:8283`. Without it, there is none. It must not be reachable from outside.                                                                                                                                               |
| `API_SECRET`                            | Required with `API_ADDRESS`. At least 32 characters, the same as the website's `SKYRA_API_SECRET`.                                                                                                                                                                                         |
| `GUILD_CLEANUP_CONFIRM_RECORDED_BEFORE` | See below.                                                                                                                                                                                                                                                                                 |
| `TWITCH_CLIENT_ID`                      | Without it, Skyra doesn't post about streams. The other Twitch variables are required with it.                                                                                                                                                                                             |
| `TWITCH_CLIENT_SECRET`                  | See above.                                                                                                                                                                                                                                                                                 |
| `TWITCH_EVENT_SUB_SECRET`               | 10 to 100 characters. Twitch signs its messages with it. Use the one that the bot before it had, or make one up for a new callback, see below.                                                                                                                                             |
| `TWITCH_EVENT_SUB_CALLBACK`             | The public `https://` address that Twitch sends its messages to. It has to lead to `TWITCH_EVENT_SUB_ADDRESS`, whatever its path is.                                                                                                                                                       |
| `TWITCH_EVENT_SUB_ADDRESS`              | The address and port to listen on for them, such as `127.0.0.1:8284`. Nothing else is there, so it can be public.                                                                                                                                                                          |

Run `aether migrate` once before the first start and after an update that changes the database. Aether refuses to start until then.

Run `aether register <application ID>` to tell Discord about the commands, once and after an update that changes them. It replaces every command that the application has, so don't run it for Skyra or Skyra Beta while the TypeScript bot runs on them.

Who can use a command is up to Discord: a server changes it in Server Settings > Integrations. The admin and moderator roles in Skyra's settings only decide who can use the website's dashboard and whom automod leaves alone.

If the secret of an existing callback changes, Twitch goes on signing with the old one and Aether refuses its messages, with a warning in the log. Delete the callback's subscriptions at Twitch then and restart Aether, so that it asks for new ones right away. Without the restart, that can take a day.

## In Docker

`aether.Dockerfile` builds an image with only the binary, whose arguments are the commands above:

```sh
docker build --file aether.Dockerfile --tag ghcr.io/skyra-project/aether .
docker run --rm --env-file aether.env ghcr.io/skyra-project/aether migrate
docker run --detach --restart unless-stopped --env-file aether.env --volume aether:/data ghcr.io/skyra-project/aether
```

`SNAPSHOT_PATH` is `/data/snapshot`, so keep the volume between containers. In a container, `API_ADDRESS` and `TWITCH_EVENT_SUB_ADDRESS` need `0.0.0.0` as the address. Publish the port of the first only to where the website runs.

Stopping takes a few seconds, and with tens of thousands of servers the snapshot takes some more. Docker waits 10 by default. Add `--stop-timeout 30`, so that it never stops her before the snapshot is there.

## It needs a database of its own

Aether uses the same tables as the TypeScript bot, so it can take over that bot's database once the bot has stopped for good. **They must never use one database at the same time.** Each remembers settings, case numbers and scheduled tasks, so they would undo each other's changes, fail to create cases, and end the same punishment twice. Nothing in the database tells them apart, so Aether cannot detect this.

The TypeScript bot does not know the notes of `/note`, which are cases of the type 16. If it ever takes the database back, `/case list` with `show` would post them for everyone.

It also does not know timeouts that are longer than the 28 days that Discord allows. Aether renews those, and without it they end after at most 28 days.

Two Aether processes cannot share a database either.

It remembers which application its data belongs to, and refuses to start with the token of another one. When it takes over the TypeScript bot's database, or the data moves to another application, run `aether adopt <application ID>` once.

## It deletes old data

30 days after Skyra was removed from a server, everything about it is deleted from the database, unless she was invited back. Servers that she left while Aether wasn't running count from the first daily check.

If more than 100 servers are due at once, something may be wrong, so nothing is deleted and an error is logged. If it is expected, set `GUILD_CLEANUP_CONFIRM_RECORDED_BEFORE` to a time after they were recorded, such as `2027-01-31T12:00:00Z`, and restart.
