import json
import sys
import uuid

from websockets.sync.client import connect


def request(ws, number, method, params):
    ws.send(json.dumps(dict(jsonrpc="2.0", id=number, method=method, params=params)))
    while True:
        reply = json.loads(ws.recv())
        if "method" not in reply and reply.get("id") == number:
            if "error" in reply:
                raise RuntimeError(reply["error"])
            return reply["result"]


url, session_id, text = sys.argv[1:]
with connect(url) as ws:
    init = request(ws, 1, "initialize", {
        "protocolVersion": 2, "info": {"name": "sender", "version": "1"}, "capabilities": {}
    })
    session = (init.get("capabilities") or {}).get("session") or {}
    meta = (session.get("prompt") or {}).get("_meta") or {}
    if (meta.get("foxfire") or {}).get("enqueuePrompt") is not True:
        raise RuntimeError("relay does not support enqueue")
    request(ws, 2, "_foxfire/enqueue_prompt", {
        "sessionId": session_id, "idempotencyKey": str(uuid.uuid4()),
        "prompt": [{"type": "text", "text": text}]
    })
