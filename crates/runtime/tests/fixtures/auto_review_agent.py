#!/usr/bin/env python3
"""ACP adapter of Claude or Codex (argv 1) with an automatic review mode.

Each prompt runs `make`. While the session reviews automatically the prompt's
first word decides: approved, denied or unchecked. In every other mode the
command asks the client, and the answer goes to outcomes.jsonl. The model
"plain" has no automatic review: Claude's adapter then runs `acceptEdits`.
"""
import json
import os
import socket
import sys
import threading
import uuid

claude = sys.argv[1] == "claude"
REVIEW = "auto" if claude else "agent"
ASK = "default" if claude else "workspace-write"
MODES = [{"id": "auto", "name": "Auto"}, {"id": "default", "name": "Manual"},
         {"id": "acceptEdits", "name": "Accept edits"}] if claude else \
        [{"id": "workspace-write", "name": "Default"}, {"id": "agent", "name": "Auto review"}]
state = {"mode": ASK, "model": "opus"}
waiting = {}
calls = 0


def send(message):
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
    sys.stdout.flush()


def log(name, value):
    with open(name + ".jsonl", "a") as output:
        output.write(json.dumps(value) + "\n")


def options():
    if not claude:
        return []
    return [{"id": "mode", "category": "mode", "currentValue": state["mode"],
             "options": [{"value": m["id"], "name": m["name"]} for m in MODES]},
            {"id": "model", "category": "model", "currentValue": state["model"],
             "options": [{"value": v, "name": v} for v in ("opus", "plain")]}]


def set_mode(mode):
    state["mode"] = "acceptEdits" if mode == "auto" and state["model"] == "plain" else mode
    log("modes", state["mode"])


def update(session, body):
    send({"method": "session/update", "params": {"sessionId": session, "update": body}})


def refuse(session, call, verdict):
    reason = {"denied": "Writes outside the project.", "unchecked": "The reviewer did not answer."}.get(verdict)
    if claude:
        if verdict == "approved":
            return
        text = "Permission for this action was denied by the Claude Code auto mode classifier." \
            if verdict == "denied" else "This is not a judgment that the action is unsafe."
        update(session, {"sessionUpdate": "tool_call_update", "toolCallId": call, "status": "failed",
                         "_meta": {"claudeCode": {"toolName": "Bash", "toolResponse": {
                             "decisionReasonType": "classifier", "decisionReason": reason, "message": text}}}})
        return
    event = {"reviewId": "r-" + call, "turnId": "native-turn", "targetItemId": call, "review": {"status": "inProgress"},
             "action": {"type": "command", "command": "/bin/bash -lc make", "cwd": "/w"}}
    update(session, {"sessionUpdate": "tool_call", "toolCallId": "guardian_assessment:r-" + call,
                     "title": "Guardian Review", "kind": "think", "rawInput": event})
    event = {**event, "review": {"status": {"unchecked": "timedOut"}.get(verdict, verdict),
                                 "riskLevel": {"denied": "high", "approved": "low"}.get(verdict),
                                 "rationale": reason}}
    update(session, {"sessionUpdate": "tool_call_update", "toolCallId": "guardian_assessment:r-" + call,
                     "status": "completed", "rawInput": None, "rawOutput": event})


def control(target):
    """The app-server end of the Supervisor's control pipe."""
    host, port = target["address"].rsplit(":", 1)
    pipe = socket.create_connection((host, int(port))).makefile("rw")
    pipe.write(target["token"] + "\n")
    pipe.flush()
    for line in pipe:
        request = json.loads(line)
        if request["method"] == "turn/settings/update":
            log("running", request["params"])
        else:
            log("reviewers", request["params"].get("approvalsReviewer"))
        pipe.write(json.dumps({"id": request["id"], "result": {}}) + "\n")
        pipe.flush()


if not claude:
    threading.Thread(target=control, daemon=True,
                     args=(json.loads(os.environ["POCKYMOE_APP_SERVER_BRIDGE"]),)).start()

for line in sys.stdin:
    message = json.loads(line)
    method = message.get("method")
    request_id = message.get("id")
    params = message.get("params") or {}
    if method is None and request_id in waiting:
        log("outcomes", message["result"]["outcome"])
        send({"id": waiting.pop(request_id), "result": {"stopReason": "end_turn"}})
    elif request_id is None:
        continue
    elif method == "initialize":
        send({"id": request_id, "result": {
            "protocolVersion": 1, "agentCapabilities": {"loadSession": True}}})
    elif method in ("session/new", "session/load"):
        send({"id": request_id, "result": {
            "sessionId": params.get("sessionId") or str(uuid.uuid4()), "configOptions": options(),
            "modes": {"currentModeId": state["mode"], "availableModes": MODES}}})
    elif method == "session/set_mode":
        set_mode(params["modeId"])
        send({"id": request_id, "result": {}})
    elif method == "session/set_config_option":
        if params["configId"] == "mode":
            set_mode(params["value"])
        else:
            state["model"] = params["value"]
            set_mode(state["mode"])
        send({"id": request_id, "result": {"configOptions": options()}})
    elif method == "session/prompt":
        calls += 1
        call = "cmd-%d" % calls
        session = params["sessionId"]
        text = params["prompt"][-1]["text"]
        started = {"toolCallId": call, "title": "make", "kind": "execute",
                   "rawInput": {"command": "make", "description": "Try %d" % calls}
                   if claude else {"command": "make", "cwd": "/w"}}
        update(session, {"sessionUpdate": "tool_call", "status": "pending", **started})
        if state["mode"] == REVIEW:
            refuse(session, call, next(v for v in ("approved", "denied", "unchecked") if v in text))
            send({"id": request_id, "result": {"stopReason": "end_turn"}})
            continue
        waiting[9000 + request_id] = request_id
        send({"id": 9000 + request_id, "method": "session/request_permission", "params": {
            "sessionId": session, "toolCall": started,
            "options": [{"optionId": "once", "name": "Allow", "kind": "allow_once"},
                        {"optionId": "no", "name": "Reject", "kind": "reject_once"}]}})
    else:
        send({"id": request_id, "error": {"code": -32601, "message": "unsupported"}})
