# Dekker MCP server

Part of #70. This standard-library Python 3 server exposes `dekker0` over MCP
stdio, using newline-delimited JSON or Content-Length framing. Build the compiler
first:

```sh
cargo build --manifest-path compiler/Cargo.toml --bin dekker0
python3 -m unittest tools/mcp/test_mcp_server.py
```

By default the server uses `compiler/target/debug/dekker0` (`dekker0.exe` on
Windows) and the repository root as its workspace. Override the binary with
`--dekker0` or `DEKKER0_BIN` (`--dekker0` takes precedence), and the workspace
with `--workspace-root`. Use absolute paths in client configurations.

The path tools accept individual `.dk` files only. Paths are resolved relative
to the workspace and must resolve inside it, including through symlinks. Package
manifests and directories are intentionally rejected because the compiler can
follow their references to other files. This is not an OS sandbox: use a trusted
workspace and compiler, and do not concurrently replace files or symlinks while
the server runs. `dekker_fmt` checks by default; `check: false` writes the file.
Compiler errors, including failed proofs and formatting checks, appear as tool
errors with the compiler's output. JSON-producing commands return their JSON in
the MCP text content.

## Linux / macOS

Replace `/path/to/dekker` with the absolute checkout path and `/usr/bin/python3`
with your Python 3 executable. In VS Code, put this in `.vscode/mcp.json`:

```json
{
  "servers": {
    "dekker": {
      "type": "stdio",
      "command": "/usr/bin/python3",
      "args": ["/path/to/dekker/tools/mcp/dekker_mcp_server.py", "--workspace-root", "/path/to/dekker"]
    }
  }
}
```

For Cursor, put the following in `.cursor/mcp.json`; for Claude Desktop, use
the same content in `claude_desktop_config.json` (macOS:
`~/Library/Application Support/Claude/claude_desktop_config.json`):

```json
{
  "mcpServers": {
    "dekker": {
      "command": "/usr/bin/python3",
      "args": ["/path/to/dekker/tools/mcp/dekker_mcp_server.py", "--workspace-root", "/path/to/dekker"]
    }
  }
}
```

Gemini CLI accepts the same `mcpServers` entry in `.gemini/settings.json`.

## Windows

For a checkout at `D:\-dev\dekker`, build from that directory using
`cargo build --manifest-path compiler\Cargo.toml --bin dekker0`. Replace the
Python path below with the path to your Python executable. This is a VS Code
`.vscode/mcp.json`:

```json
{
  "servers": {
    "dekker": {
      "type": "stdio",
      "command": "C:\\Python313\\python.exe",
      "args": ["D:\\-dev\\dekker\\tools\\mcp\\dekker_mcp_server.py", "--workspace-root", "D:\\-dev\\dekker"]
    }
  }
}
```

For Cursor `.cursor/mcp.json`, Claude Desktop
`%APPDATA%\Claude\claude_desktop_config.json`, or Gemini CLI
`.gemini/settings.json`, use:

```json
{
  "mcpServers": {
    "dekker": {
      "command": "C:\\Python313\\python.exe",
      "args": ["D:\\-dev\\dekker\\tools\\mcp\\dekker_mcp_server.py", "--workspace-root", "D:\\-dev\\dekker"]
    }
  }
}
```
