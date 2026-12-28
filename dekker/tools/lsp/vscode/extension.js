"use strict";

const vscode = require("vscode");
const { spawn } = require("child_process");
const path = require("path");

function activate(context) {
    const config = vscode.workspace.getConfiguration("dekker");
    const server = config.get("serverPath") || path.resolve(__dirname, "..", "dekker_lsp_server.py");
    const compiler = config.get("dekker0Path");
    const child = spawn(config.get("pythonPath"), [server, ...(compiler ? ["--dekker0", compiler] : [])]);
    const output = vscode.window.createOutputChannel("Dekker");
    const diagnostics = vscode.languages.createDiagnosticCollection("dekker");
    const pending = new Map();
    let nextId = 0;
    let buffer = Buffer.alloc(0);
    let stopped = false;
    const send = message => {
        if (stopped || !child.stdin.writable) return;
        const body = Buffer.from(JSON.stringify({ jsonrpc: "2.0", ...message }), "utf8");
        child.stdin.write(Buffer.concat([Buffer.from(`Content-Length: ${body.length}\r\n\r\n`), body]));
    };
    const notify = (method, params) => send({ method, params });
    const request = (method, params) => new Promise((resolve, reject) => {
        if (stopped) return reject(new Error("Dekker language server stopped"));
        const id = ++nextId;
        pending.set(id, { resolve, reject });
        send({ id, method, params });
    });
    const asRange = range => new vscode.Range(range.start.line, range.start.character, range.end.line, range.end.character);
    const asPosition = position => ({ line: position.line, character: position.character });
    const asLspRange = range => ({ start: asPosition(range.start), end: asPosition(range.end) });
    const doc = document => ({ uri: document.uri.toString() });
    const edit = changes => {
        const result = new vscode.WorkspaceEdit();
        for (const [uri, edits] of Object.entries(changes || {})) {
            for (const item of edits) result.replace(vscode.Uri.parse(uri), asRange(item.range), item.newText);
        }
        return result;
    };
    function receive(message) {
        if (message.method === "textDocument/publishDiagnostics") {
            diagnostics.set(vscode.Uri.parse(message.params.uri), message.params.diagnostics.map(item => {
                const diagnostic = new vscode.Diagnostic(asRange(item.range), item.message, (item.severity || 1) - 1);
                diagnostic.code = item.code;
                diagnostic.source = item.source;
                return diagnostic;
            }));
        } else if (pending.has(message.id)) {
            const promise = pending.get(message.id);
            pending.delete(message.id);
            if (message.error) promise.reject(new Error(message.error.message));
            else promise.resolve(message.result);
        }
    }
    child.stdout.on("data", chunk => {
        buffer = Buffer.concat([buffer, chunk]);
        while (true) {
            const end = buffer.indexOf("\r\n\r\n");
            if (end < 0) break;
            const header = buffer.subarray(0, end).toString("ascii");
            const match = /(?:^|\r\n)Content-Length:\s*(\d+)/i.exec(header);
            if (!match) { output.appendLine("Invalid LSP header"); buffer = Buffer.alloc(0); break; }
            const length = Number(match[1]);
            if (buffer.length < end + 4 + length) break;
            const body = buffer.subarray(end + 4, end + 4 + length);
            buffer = buffer.subarray(end + 4 + length);
            try { receive(JSON.parse(body.toString("utf8"))); }
            catch (error) { output.appendLine(String(error)); }
        }
    });
    child.stderr.on("data", chunk => output.append(chunk.toString()));
    function stop(error) {
        if (stopped) return;
        stopped = true;
        for (const promise of pending.values()) promise.reject(error);
        pending.clear();
        diagnostics.clear();
        output.appendLine(error.message);
    }
    child.on("error", error => stop(error));
    child.on("exit", () => stop(new Error("Dekker language server exited")));
    const opened = new Set();
    function open(document) {
        const uri = document.uri.toString();
        if (document.languageId !== "dekker" || opened.has(uri)) return;
        opened.add(uri);
        notify("textDocument/didOpen", { textDocument: { uri, languageId: "dekker", version: document.version, text: document.getText() } });
    }
    const ready = request("initialize", { processId: process.pid, capabilities: {}, rootUri: null }).then(() => {
        notify("initialized", {});
        vscode.workspace.textDocuments.forEach(open);
    });
    ready.catch(error => output.appendLine(String(error)));
    const selector = { language: "dekker" };
    context.subscriptions.push(output, diagnostics,
        vscode.workspace.onDidOpenTextDocument(document => { ready.then(() => open(document)).catch(() => {}); }),
        vscode.workspace.onDidChangeTextDocument(event => {
            if (opened.has(event.document.uri.toString())) notify("textDocument/didChange", { textDocument: { ...doc(event.document), version: event.document.version }, contentChanges: [{ text: event.document.getText() }] });
        }),
        vscode.workspace.onDidSaveTextDocument(document => {
            if (opened.has(document.uri.toString())) notify("textDocument/didSave", { textDocument: doc(document), text: document.getText() });
        }),
        vscode.workspace.onDidCloseTextDocument(document => {
            if (opened.delete(document.uri.toString())) notify("textDocument/didClose", { textDocument: doc(document) });
        }),
        vscode.languages.registerHoverProvider(selector, { async provideHover(document, position) {
            await ready;
            const result = await request("textDocument/hover", { textDocument: doc(document), position: asPosition(position) });
            return result ? new vscode.Hover(new vscode.MarkdownString(result.contents.value)) : null;
        } }),
        vscode.languages.registerDefinitionProvider(selector, { async provideDefinition(document, position) {
            await ready;
            const result = await request("textDocument/definition", { textDocument: doc(document), position: asPosition(position) });
            return result ? new vscode.Location(vscode.Uri.parse(result.uri), asRange(result.range)) : null;
        } }),
        vscode.languages.registerDocumentFormattingEditProvider(selector, { async provideDocumentFormattingEdits(document, options) {
            await ready;
            const result = await request("textDocument/formatting", { textDocument: doc(document), options });
            return (result || []).map(item => vscode.TextEdit.replace(asRange(item.range), item.newText));
        } }),
        vscode.languages.registerCodeActionsProvider(selector, { async provideCodeActions(document, range, context) {
            await ready;
            const result = await request("textDocument/codeAction", { textDocument: doc(document), range: asLspRange(range), context: { diagnostics: [], ...(context.only ? { only: [context.only.value] } : {}) } });
            return (result || []).map(item => {
                const action = new vscode.CodeAction(item.title, vscode.CodeActionKind.Empty.append(item.kind));
                if (item.edit) action.edit = edit(item.edit.changes);
                if (item.disabled) action.disabled = item.disabled;
                return action;
            });
        } }, { providedCodeActionKinds: [vscode.CodeActionKind.QuickFix, vscode.CodeActionKind.Source.append("format")] }),
        { dispose() { if (!stopped) { request("shutdown", null).then(() => { notify("exit", null); child.stdin.end(); }).catch(() => child.kill()); } } }
    );
}

module.exports = { activate };
