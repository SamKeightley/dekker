# Dekker language server

Part of #70 (Phase 8, R077). The server uses Python 3 and the standard library only.
Build the compiler from the repository root:

```sh
cargo build --manifest-path compiler/Cargo.toml --bin dekker0
python3 -m unittest tools/lsp/test_lsp_server.py
```

Run `python3 /absolute/path/to/dekker/tools/lsp/dekker_lsp_server.py` over
stdio. The server looks for `compiler/target/release/dekker0`, then
`compiler/target/debug/dekker0`, then `dekker0` on `PATH`. Override this with
`DEKKER0_BIN` or `--dekker0 /absolute/path/to/dekker0` (the flag takes
precedence). Buffers are checked in temporary files, not written to the source
file. Compiler repair suggestions are informational: review them manually.
Region sizes in hover are raw column payload estimates, not total allocated
memory; the compiler reports the latter as unknown.

## VS Code

Link the bundled extension into the extensions directory and reload VS Code:

```sh
ln -s /absolute/path/to/dekker/tools/lsp/vscode ~/.vscode/extensions/dekker-lang.dekker
```

On other platforms use the corresponding VS Code extensions directory. The
extension provides highlighting and starts the server without npm packages.
Set `dekker.pythonPath`, `dekker.serverPath`, or `dekker.dekker0Path` in VS Code
settings if the defaults are unsuitable. Keep the extension next to the server
or set `dekker.serverPath` explicitly.

## Neovim

With `nvim-lspconfig` installed, configure the server and file type in Lua:

```lua
vim.filetype.add({ extension = { dk = "dekker" } })
local configs = require("lspconfig.configs")
configs.dekker = {
  default_config = {
    cmd = { "python3", "/absolute/path/to/dekker/tools/lsp/dekker_lsp_server.py" },
    filetypes = { "dekker" },
    root_dir = require("lspconfig.util").root_pattern("dekker.toml", ".git"),
    single_file_support = true,
  },
}
require("lspconfig").dekker.setup({})
```

## Helix

Add to `languages.toml`:

```toml
[language-server.dekker]
command = "python3"
args = ["/absolute/path/to/dekker/tools/lsp/dekker_lsp_server.py"]

[[language]]
name = "dekker"
scope = "source.dekker"
file-types = ["dk"]
roots = ["dekker.toml", ".git"]
language-servers = ["dekker"]
comment-token = "//"
indent = { tab-width = 4, unit = "    " }
```

## Zed

Zed requires an extension to register a new language and language server; the
VS Code TextMate bundle is not a Zed extension. Once a Dekker Zed extension has
registered a server named `dekker`, its binary can be overridden in Zed's
`settings.json`:

```json
{
  "lsp": {
    "dekker": {
      "binary": {
        "path": "python3",
        "arguments": ["/absolute/path/to/dekker/tools/lsp/dekker_lsp_server.py"]
      }
    }
  }
}
```
