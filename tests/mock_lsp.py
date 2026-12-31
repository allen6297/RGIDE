#!/usr/bin/env python3
"""Minimal LSP server for RGIDE tests. Capabilities come from MOCK_LSP_CAPS."""

import json
import os
import sys

CAPS = {
    item.strip()
    for item in os.environ.get("MOCK_LSP_CAPS", "definition,references,rename,codeAction").split(",")
    if item.strip()
}


def read_message():
    headers = {}
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line in (b"\r\n", b"\n"):
            break
        key, _, value = line.decode().partition(":")
        headers[key.strip().lower()] = value.strip()
    length = int(headers.get("content-length", "0"))
    body = sys.stdin.buffer.read(length)
    return json.loads(body)


def write_message(payload):
    body = json.dumps(payload).encode()
    sys.stdout.buffer.write(f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
    sys.stdout.buffer.flush()


def capabilities():
    caps = {
        "textDocumentSync": 1,
        "hoverProvider": True,
    }
    if "definition" in CAPS:
        caps["definitionProvider"] = True
    if "references" in CAPS:
        caps["referencesProvider"] = True
    if "rename" in CAPS:
        caps["renameProvider"] = True
    if "codeAction" in CAPS:
        caps["codeActionProvider"] = True
    if "workspaceDiagnostic" in CAPS:
        caps["diagnosticProvider"] = {
            "interFileDependencies": True,
            "workspaceDiagnostics": True,
        }
    return caps


DOCS = {}


def main():
    while True:
        msg = read_message()
        if msg is None:
            return
        method = msg.get("method")
        msg_id = msg.get("id")
        params = msg.get("params") or {}
        if method == "initialize":
            write_message(
                {
                    "jsonrpc": "2.0",
                    "id": msg_id,
                    "result": {"capabilities": capabilities(), "serverInfo": {"name": "mock"}},
                }
            )
        elif method == "shutdown":
            write_message({"jsonrpc": "2.0", "id": msg_id, "result": None})
        elif method == "exit":
            return
        elif method == "textDocument/didOpen":
            doc = params["textDocument"]
            DOCS[doc["uri"]] = doc["text"]
            publish(doc["uri"], doc["text"])
        elif method == "textDocument/didChange":
            uri = params["textDocument"]["uri"]
            text = params["contentChanges"][-1]["text"]
            DOCS[uri] = text
            publish(uri, text)
        elif method == "textDocument/didClose":
            DOCS.pop(params["textDocument"]["uri"], None)
        elif method == "textDocument/definition" and "definition" in CAPS:
            uri = params["textDocument"]["uri"]
            write_message(
                {
                    "jsonrpc": "2.0",
                    "id": msg_id,
                    "result": {
                        "uri": uri,
                        "range": {
                            "start": {"line": 0, "character": 3},
                            "end": {"line": 0, "character": 8},
                        },
                    },
                }
            )
        elif method == "textDocument/references" and "references" in CAPS:
            uri = params["textDocument"]["uri"]
            write_message(
                {
                    "jsonrpc": "2.0",
                    "id": msg_id,
                    "result": [
                        {
                            "uri": uri,
                            "range": {
                                "start": {"line": 0, "character": 3},
                                "end": {"line": 0, "character": 8},
                            },
                        },
                        {
                            "uri": uri,
                            "range": {
                                "start": {"line": 1, "character": 4},
                                "end": {"line": 1, "character": 9},
                            },
                        },
                    ],
                }
            )
        elif method == "textDocument/rename" and "rename" in CAPS:
            uri = params["textDocument"]["uri"]
            name = params["newName"]
            write_message(
                {
                    "jsonrpc": "2.0",
                    "id": msg_id,
                    "result": {
                        "changes": {
                            uri: [
                                {
                                    "range": {
                                        "start": {"line": 0, "character": 3},
                                        "end": {"line": 0, "character": 8},
                                    },
                                    "newText": name,
                                }
                            ]
                        }
                    },
                }
            )
        elif method == "textDocument/codeAction" and "codeAction" in CAPS:
            uri = params["textDocument"]["uri"]
            write_message(
                {
                    "jsonrpc": "2.0",
                    "id": msg_id,
                    "result": [
                        {
                            "title": "Insert ';'",
                            "kind": "quickfix",
                            "edit": {
                                "changes": {
                                    uri: [
                                        {
                                            "range": {
                                                "start": {"line": 0, "character": 0},
                                                "end": {"line": 0, "character": 0},
                                            },
                                            "newText": ";",
                                        }
                                    ]
                                }
                            },
                        }
                    ],
                }
            )
        elif method == "workspace/diagnostic" and "workspaceDiagnostic" in CAPS:
            items = []
            for uri, text in DOCS.items():
                items.append(
                    {
                        "uri": uri,
                        "kind": "full",
                        "items": diagnostics_for(text),
                    }
                )
            write_message({"jsonrpc": "2.0", "id": msg_id, "result": {"items": items}})
        elif msg_id is not None:
            write_message(
                {
                    "jsonrpc": "2.0",
                    "id": msg_id,
                    "error": {"code": -32601, "message": "method not found"},
                }
            )


def diagnostics_for(text):
    if "BAD" in text:
        return [
            {
                "range": {
                    "start": {"line": 0, "character": 0},
                    "end": {"line": 0, "character": 3},
                },
                "severity": 1,
                "message": "mock error",
            }
        ]
    return []


def publish(uri, text):
    write_message(
        {
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": {"uri": uri, "diagnostics": diagnostics_for(text)},
        }
    )


if __name__ == "__main__":
    main()
