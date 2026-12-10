# Scripted stand provider

This standalone Node.js provider supplies finite, deterministic OpenAI Chat Completions streams to a private Pi fixture. It binds **only** `127.0.0.1` and never contacts an upstream provider. It does not start Pi, the App, or Core, or isolate their credentials: the stand must supply a private Pi home and remove real credentials itself. Node 18 or later is required.

Create a UTF-8 JSON script, for example:

```json
[
  { "text": "First answer" },
  { "toolCalls": [{ "id": "call-1", "name": "read", "arguments": { "path": "example.txt" } }] },
  { "text": "Finished" }
]
```

Each valid streaming request consumes one entry, in arrival/body-completion order. Tool calls use Pi's actual tool names and argument schemas. Text and `toolCalls` can occur in the same reply; `toolCalls` must be nonempty and arguments must be a JSON object. There is no prompt matching, delay, retry or automatic reset. Exhaustion returns HTTP 409; use a new process for a new scenario. Invalid requests do not consume a reply. This is a deliberately narrow fake, not a general OpenAI server: only `POST /v1/chat/completions` with `stream: true` is supported.

Start on the same OS/network namespace as the Pi process, with a writable piped stdin:

```text
node provider.mjs path/to/script.json [port]
```

Port defaults to 0 (OS-selected). Once listening, stdout emits exactly one JSON line, e.g. `{"event":"ready","port":12345,"baseUrl":"http://127.0.0.1:12345/v1"}`. Wait for that line before starting Pi. Startup errors go to stderr and exit nonzero. Separate Windows and WSL Pi processes may need separate providers: do not assume one side's loopback reaches the other. The owner must send `shutdown\n` to stdin or close stdin, then wait for process exit; SIGINT/SIGTERM also request shutdown where supported. Do not launch detached with stdin already closed.

Configure the fixture's private `models.json` using the emitted base URL and a dummy key (never a real credential):

```json
{
  "providers": {
    "stand": {
      "baseUrl": "http://127.0.0.1:PORT/v1",
      "api": "openai-completions",
      "apiKey": "stand-dummy",
      "models": [{ "id": "stand-model", "name": "Stand model", "reasoning": false, "input": ["text"], "contextWindow": 128000, "maxTokens": 4096 }]
    }
  }
}
```

The stand host reads `scenarios/<scenario>.provider.json` on each side, so a scenario supplies its own reply sequence. The fixture selects provider `stand`, model `stand-model`, and thinking off. Build the JSON programmatically with the actual port. No request or prompt data is logged by this provider. The caller must enforce any scenario timeout and clean up its child process.

Run the focused protocol unit tests with `node --test tools/stand/provider/provider.test.mjs`. A real-Pi/Windows/WSL end-to-end check belongs to the isolated stand; these unit tests do not establish that cross-process integration.
