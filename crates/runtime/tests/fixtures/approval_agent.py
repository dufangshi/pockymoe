#!/usr/bin/env python3
"""ACP agent whose every prompt asks for one approval.

It ends the turn only after that approval is answered, also when the turn was
cancelled meanwhile, and logs each outcome to outcomes.jsonl.
"""
import json
import sys
import uuid

waiting = {}


def send(message):
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
    sys.stdout.flush()


def log(name, value):
    with open(name + ".jsonl", "a") as output:
        output.write(json.dumps(value) + "\n")


for line in sys.stdin:
    message = json.loads(line)
    method = message.get("method")
    request_id = message.get("id")
    params = message.get("params") or {}
    if method is None and request_id in waiting:
        outcome = message["result"]["outcome"]
        log("outcomes", outcome)
        stop = "cancelled" if outcome["outcome"] == "cancelled" else "end_turn"
        send({"id": waiting.pop(request_id), "result": {"stopReason": stop}})
    elif request_id is None:
        continue
    elif method == "initialize":
        send({"id": request_id, "result": {
            "protocolVersion": 1, "agentCapabilities": {"loadSession": True}}})
    elif method in ("session/new", "session/load"):
        send({"id": request_id, "result": {
            "sessionId": params.get("sessionId") or str(uuid.uuid4())}})
    elif method == "session/prompt":
        ask = 9000 + request_id
        waiting[ask] = request_id
        send({"id": ask, "method": "session/request_permission", "params": {
            "sessionId": params["sessionId"],
            "toolCall": {"toolCallId": "cmd", "title": "rm -rf build", "kind": "execute",
                         "status": "pending", "rawInput": {"command": "rm -rf build"}},
            "options": [
                {"optionId": "always", "name": "Always allow", "kind": "allow_always"},
                {"optionId": "once", "name": "Allow", "kind": "allow_once"},
                {"optionId": "no", "name": "Reject", "kind": "reject_once"}]}})
    else:
        send({"id": request_id, "error": {"code": -32601, "message": "unsupported"}})
