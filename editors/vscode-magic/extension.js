"use strict";

const vscode = require("vscode");
const { spawn } = require("child_process");

class MagicLspClient {
  constructor(output, diagnostics) {
    this.output = output;
    this.diagnostics = diagnostics;
    this.proc = null;
    this.buf = Buffer.alloc(0);
    this.nextId = 1;
    this.pending = new Map();
    this.ready = false;
    this.warnedMissing = false;
    this.starting = null;
  }

  async ensureStarted() {
    if (this.proc && this.ready) {
      return true;
    }
    if (this.starting) {
      return this.starting;
    }
    this.starting = this.startInternal();
    const ok = await this.starting;
    this.starting = null;
    return ok;
  }

  async startInternal() {
    const cfg = vscode.workspace.getConfiguration("magic");
    const cmd = cfg.get("lsp.command", "magic");
    const args = cfg.get("lsp.args", ["lsp"]);
    const cwd =
      vscode.workspace.workspaceFolders &&
      vscode.workspace.workspaceFolders.length > 0
        ? vscode.workspace.workspaceFolders[0].uri.fsPath
        : undefined;

    let proc;
    try {
      proc = spawn(cmd, args, { cwd, stdio: ["pipe", "pipe", "pipe"] });
    } catch (err) {
      this.notifyMissing(cmd, err.message);
      return false;
    }

    this.proc = proc;
    this.buf = Buffer.alloc(0);
    this.ready = false;

    const spawnOk = await new Promise((resolve) => {
      let settled = false;
      proc.once("spawn", () => {
        if (!settled) {
          settled = true;
          resolve(true);
        }
      });
      proc.once("error", (err) => {
        if (!settled) {
          settled = true;
          this.proc = null;
          this.notifyMissing(cmd, err.message);
          resolve(false);
        }
      });
    });

    if (!spawnOk) {
      return false;
    }

    proc.stdout.on("data", (chunk) => this.onData(chunk));
    proc.stderr.on("data", (chunk) => {
      this.output.append(chunk.toString("utf8"));
    });
    proc.on("exit", (code) => {
      this.ready = false;
      this.proc = null;
      for (const [, entry] of this.pending) {
        entry.reject(new Error("magic lsp exited (" + code + ")"));
      }
      this.pending.clear();
    });

    const rootUri =
      vscode.workspace.workspaceFolders &&
      vscode.workspace.workspaceFolders.length > 0
        ? vscode.workspace.workspaceFolders[0].uri.toString()
        : null;

    try {
      await this.request("initialize", {
        processId: process.pid,
        rootUri,
        capabilities: {
          textDocument: {
            hover: { contentFormat: ["markdown", "plaintext"] },
            definition: {},
            formatting: {},
            publishDiagnostics: {},
          },
        },
      });
      this.notify("initialized", {});
      this.ready = true;
      for (const doc of vscode.workspace.textDocuments) {
        if (doc.languageId === "magic") {
          this.didOpen(doc);
        }
      }
      return true;
    } catch (err) {
      this.output.appendLine("magic lsp initialize failed: " + err.message);
      this.stop();
      return false;
    }
  }

  notifyMissing(cmd, detail) {
    this.output.appendLine("Failed to start `" + cmd + "`: " + detail);
    if (!this.warnedMissing) {
      this.warnedMissing = true;
      vscode.window.showWarningMessage(
        "Magic LSP could not start (`" +
          cmd +
          "`). Install `magic` or set `magic.lsp.command` in settings."
      );
    }
  }

  sendRaw(msg) {
    if (!this.proc || !this.proc.stdin.writable) {
      return;
    }
    const body = Buffer.from(JSON.stringify(msg), "utf8");
    const header = Buffer.from(
      "Content-Length: " + body.length + "\r\n\r\n",
      "ascii"
    );
    this.proc.stdin.write(Buffer.concat([header, body]));
  }

  request(method, params) {
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.sendRaw({ jsonrpc: "2.0", id, method, params });
    });
  }

  notify(method, params) {
    this.sendRaw({ jsonrpc: "2.0", method, params });
  }

  onData(chunk) {
    this.buf = Buffer.concat([this.buf, chunk]);
    while (true) {
      const headerEnd = this.buf.indexOf("\r\n\r\n");
      if (headerEnd === -1) {
        return;
      }
      const headerText = this.buf.slice(0, headerEnd).toString("ascii");
      const match = /Content-Length:\s*(\d+)/i.exec(headerText);
      if (!match) {
        this.buf = this.buf.slice(headerEnd + 4);
        continue;
      }
      const len = parseInt(match[1], 10);
      const total = headerEnd + 4 + len;
      if (this.buf.length < total) {
        return;
      }
      const payload = this.buf.slice(headerEnd + 4, total).toString("utf8");
      this.buf = this.buf.slice(total);
      try {
        this.onMessage(JSON.parse(payload));
      } catch (err) {
        this.output.appendLine("magic lsp JSON error: " + err.message);
      }
    }
  }

  onMessage(msg) {
    if (msg.id !== undefined && this.pending.has(msg.id)) {
      const entry = this.pending.get(msg.id);
      this.pending.delete(msg.id);
      if (msg.error) {
        entry.reject(new Error(msg.error.message || "LSP error"));
      } else {
        entry.resolve(msg.result);
      }
      return;
    }
    if (msg.method === "textDocument/publishDiagnostics" && msg.params) {
      const uri = vscode.Uri.parse(msg.params.uri);
      const items = (msg.params.diagnostics || []).map((d) => {
        const range = toVsRange(d.range);
        const sev = toVsSeverity(d.severity);
        const diag = new vscode.Diagnostic(range, d.message || "", sev);
        if (d.code !== undefined) {
          diag.code = d.code;
        }
        diag.source = d.source || "magic";
        return diag;
      });
      this.diagnostics.set(uri, items);
    }
  }

  didOpen(doc) {
    if (!this.ready) {
      return;
    }
    this.notify("textDocument/didOpen", {
      textDocument: {
        uri: doc.uri.toString(),
        languageId: "magic",
        version: doc.version,
        text: doc.getText(),
      },
    });
  }

  didChange(doc) {
    if (!this.ready) {
      return;
    }
    this.notify("textDocument/didChange", {
      textDocument: {
        uri: doc.uri.toString(),
        version: doc.version,
      },
      contentChanges: [{ text: doc.getText() }],
    });
  }

  didSave(doc) {
    if (!this.ready) {
      return;
    }
    this.notify("textDocument/didSave", {
      textDocument: { uri: doc.uri.toString() },
      text: doc.getText(),
    });
  }

  didClose(doc) {
    this.diagnostics.delete(doc.uri);
    if (!this.ready) {
      return;
    }
    this.notify("textDocument/didClose", {
      textDocument: { uri: doc.uri.toString() },
    });
  }

  async stop() {
    const proc = this.proc;
    this.proc = null;
    this.ready = false;
    if (!proc) {
      return;
    }
    try {
      const body = Buffer.from(
        JSON.stringify({ jsonrpc: "2.0", id: this.nextId++, method: "shutdown", params: null }),
        "utf8"
      );
      const exitBody = Buffer.from(
        JSON.stringify({ jsonrpc: "2.0", method: "exit", params: null }),
        "utf8"
      );
      if (proc.stdin.writable) {
        proc.stdin.write(
          "Content-Length: " + body.length + "\r\n\r\n" + body.toString("utf8")
        );
        proc.stdin.write(
          "Content-Length: " + exitBody.length + "\r\n\r\n" + exitBody.toString("utf8")
        );
        proc.stdin.end();
      }
    } catch (_) {}
    setTimeout(() => {
      try {
        proc.kill();
      } catch (_) {}
    }, 300);
  }
}

function toVsRange(r) {
  if (!r || !r.start || !r.end) {
    return new vscode.Range(0, 0, 0, 0);
  }
  return new vscode.Range(
    new vscode.Position(r.start.line || 0, r.start.character || 0),
    new vscode.Position(r.end.line || 0, r.end.character || 0)
  );
}

function toVsSeverity(s) {
  if (s === 2) return vscode.DiagnosticSeverity.Warning;
  if (s === 3) return vscode.DiagnosticSeverity.Information;
  if (s === 4) return vscode.DiagnosticSeverity.Hint;
  return vscode.DiagnosticSeverity.Error;
}

let activeClient = null;

async function activate(context) {
  const output = vscode.window.createOutputChannel("Magic LSP");
  const diagnostics = vscode.languages.createDiagnosticCollection("magic");
  const client = new MagicLspClient(output, diagnostics);
  activeClient = client;

  context.subscriptions.push(output, diagnostics);

  await client.ensureStarted();

  context.subscriptions.push(
    vscode.workspace.onDidOpenTextDocument(async (doc) => {
      if (doc.languageId === "magic" && (await client.ensureStarted())) {
        client.didOpen(doc);
      }
    }),
    vscode.workspace.onDidChangeTextDocument(async (ev) => {
      if (ev.document.languageId === "magic" && (await client.ensureStarted())) {
        client.didChange(ev.document);
      }
    }),
    vscode.workspace.onDidSaveTextDocument(async (doc) => {
      if (doc.languageId === "magic" && (await client.ensureStarted())) {
        client.didSave(doc);
      }
    }),
    vscode.workspace.onDidCloseTextDocument((doc) => {
      if (doc.languageId === "magic") {
        client.didClose(doc);
      }
    }),
    vscode.languages.registerHoverProvider("magic", {
      async provideHover(doc, pos) {
        if (!(await client.ensureStarted())) {
          return null;
        }
        try {
          const res = await client.request("textDocument/hover", {
            textDocument: { uri: doc.uri.toString() },
            position: { line: pos.line, character: pos.character },
          });
          if (!res || !res.contents) {
            return null;
          }
          const md =
            typeof res.contents === "string"
              ? new vscode.MarkdownString(res.contents)
              : new vscode.MarkdownString(res.contents.value || "");
          return new vscode.Hover(md, res.range ? toVsRange(res.range) : undefined);
        } catch (_) {
          return null;
        }
      },
    }),
    vscode.languages.registerDefinitionProvider("magic", {
      async provideDefinition(doc, pos) {
        if (!(await client.ensureStarted())) {
          return null;
        }
        try {
          const res = await client.request("textDocument/definition", {
            textDocument: { uri: doc.uri.toString() },
            position: { line: pos.line, character: pos.character },
          });
          if (!res) {
            return null;
          }
          const list = Array.isArray(res) ? res : [res];
          return list
            .filter((loc) => loc && loc.uri && loc.range)
            .map((loc) => new vscode.Location(vscode.Uri.parse(loc.uri), toVsRange(loc.range)));
        } catch (_) {
          return null;
        }
      },
    }),
    vscode.languages.registerDocumentFormattingEditProvider("magic", {
      async provideDocumentFormattingEdits(doc) {
        if (!(await client.ensureStarted())) {
          return [];
        }
        try {
          const res = await client.request("textDocument/formatting", {
            textDocument: { uri: doc.uri.toString() },
            options: { tabSize: 4, insertSpaces: true },
          });
          if (!Array.isArray(res)) {
            return [];
          }
          return res.map((ed) =>
            vscode.TextEdit.replace(toVsRange(ed.range), ed.newText || "")
          );
        } catch (_) {
          return [];
        }
      },
    }),
    vscode.commands.registerCommand("magic.restartLsp", async () => {
      client.warnedMissing = false;
      await client.stop();
      const ok = await client.ensureStarted();
      if (ok) {
        vscode.window.showInformationMessage("Magic LSP restarted.");
      }
    })
  );
}

async function deactivate() {
  if (activeClient) {
    await activeClient.stop();
    activeClient = null;
  }
}

module.exports = { activate, deactivate };
