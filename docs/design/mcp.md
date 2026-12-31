# MCP servers an admin adds

Status: implemented, December 2026 (issue #294). How to use it is in the README's
[MCP servers](../../README.md#mcp-servers); this is how it is built, and why.

## Layers

- `src/mcp/transport.rs` and `src/mcp/http.rs`: the protocol is rmcp's (both eras: 2026-07-28
  without sessions, and the `initialize` handshake before it), spoken over cedar's own reqwest
  client. No rmcp type leaves these two files: the rest of cedar sees `McpTransport` (discover,
  list, call) and `McpError`, which says whether a call may be made again.
- `src/mcp/auth.rs`: `McpAuth`, what a request carries to be let in. `prepare` makes it ready
  before each try, under the scope of whoever asks the server something, and renews a token that
  is due then, so the request for it is recorded as theirs (`cedar_egress`). One renewal of a
  token runs at a time and takes from the request's time. A request that stops waiting leaves
  the renewal it began, which goes on to its end so the refresh token it brings is saved, and
  none if it was still waiting for its turn: against an authorization server that hangs, nothing
  queues up behind requests that are gone. A refusal counts for the token refused, waits for no
  renewal, and leaves one that another request renewed since.
- The headers `prepare` returns belong to a connection (`CedarHttp`), whose requests rmcp sends
  from its own tasks. A renewed token replaces the one it carries. A connection opened with a
  token never goes on without one, nor the other way round: a server that answers anyone would
  leave the tools it keeps for who signed in out of the rest of a listing, and cedar would take
  them for gone.
- `src/mcp/acl.rs`: what a server says (names, schemas, descriptions, content) turned into what
  cedar's tools and models take.
- `src/mcp/review.rs`: pure functions. A tool's definition is its canonical JSON; its `sha` covers
  that and the server's fingerprint (URL, header names, whether cedar signs in with OAuth, tool
  filter), so another address is another tool. `next` moves a tool between `pending`,
  `approved`, `blocked` and `gone`; `offered` is `approved` with `approved_sha == sha`. The lint
  looks for what tool poisoning uses.
- `src/mcp/store.rs` (tables of `migrations/0027_mcp.sql`), `src/mcp/registry.rs` (one runtime per
  server: its transport, breaker, last listing and the tools it offers now) and
  `src/integrations_mcp.rs` (the admin routes and `MCP_SERVERS_FILE`).
- `src/mcp/oauth.rs`: signing in to a server that asks for OAuth (discovery, PKCE, the code for
  tokens), and `OAuthAuth`, the `McpAuth` that sends the access token and renews it. The client and
  the tokens are secrets of the server (`mcp:{id}:oauth:client`, `mcp:{id}:oauth:tokens`), so no
  table changes. A renewal holds the server's lock (`McpRegistry::oauth_lock`) from reading the
  tokens to saving the new ones, and a `PUT`, a `DELETE` or the end of a sign-in takes it before
  changing them: a refresh token may be good for one use only.

## Invariants

1. A tool reaches the model only when its current definition is the one an admin approved, and an
   approval names the `sha` the admin was shown, so a definition changed between reading and
   clicking is not approved. The check is made again when the call is made.
2. Calls that change something never run beside another call of the same turn.
3. A write asks first in an interactive run (rule `mcp`), with every argument shown; "always" is
   remembered for that tool's whole `sha` only.
4. A call whose answer was lost is never made again by cedar: the model is told it may have been
   done, the same write is refused for the rest of the run, and a held one becomes `unknown` and
   needs `"force": true`.
5. Header values are encrypted at rest and never leave in an answer, an event or a log; a saved
   value is not sent to a URL on another host than the one it was saved for.
6. Servers are reached at public `https` addresses only (IP literals included), with no redirect
   and no proxy, unless `MCP_ALLOW_PRIVATE=on`.
7. Private runs get no MCP tool.
8. A held call is sent only if the tool's definition is still the one it was held with.
9. A server's tools are named `<id>__<name>`; ids can't take the prefix of one of cedar's groups.
10. A tool keeps its name for as long as its server lists it.
11. An OAuth token is asked for one server (`resource`) and sent to that server alone, even by a
    call still under way at the URL it had before; another URL, another client, another issuer or
    another scope forgets it. A sign-in is finished once, by an admin, within
    10 minutes, and only with the PKCE verifier of the request that started it, for the server,
    client and scope it started with. A client's secret, its codes and its refresh token go only to the
    authorization server the admin named as its issuer; its secret follows the server to another
    host, or the client to another issuer, only when the admin gives it again. Tokens note the
    client and the issuer that gave them, and are renewed only as that client, there, whatever two
    admins saving the server at once did meanwhile.

Once a run has read what others wrote (rule `taint`), "always" no longer counts for MCP writes,
and a run nobody watches doesn't make them unless it holds them.

## Decisions

- Review by definition rather than by server: one server's tools change independently, and an
  approved server could otherwise add a poisoned tool unseen.
- A header's value is not part of the fingerprint: rotating a token keeps the reviews. Its name is:
  another header is another identity at the server.
- Discovery happens when a run starts, within a budget, not at startup: a slow server delays
  nothing, and the next run sees what a late listing found.
- Gmail and Calendar keep their own path (Google's MCP servers), through the same transport.
- OAuth goes through cedar's own HTTP client, not rmcp's `auth` feature, which would bring a second
  reqwest and TLS stack. The client is one the admin registered: company authorization servers
  (LemonLDAP::NG, Keycloak) seldom open dynamic registration, and a client ID metadata document
  needs cedar at a public https address. Signing in to OAuth makes another identity at the server,
  as a header does: switching to it sends the tools back to review.
- The admin names the client's authorization server (`issuer`), rather than cedar taking the one the
  MCP server names: the client and its secret belong to that authorization server, and an MCP
  server naming another one would otherwise collect them, with the code where the authorization
  server doesn't send `iss` (a mix-up).
- An admin may give the scope to ask for, in place of the one the MCP server names: the MCP
  specification tells servers not to name `offline_access`, and without it many authorization
  servers end cedar's tokens with the person's own session.
- The run's taint lives in the agent loop's `Breaker`, with its other per-run state.
