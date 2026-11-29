---
tags: [python, ffi, ipc]
---
# Out of process

Run the foreign code as its own program and exchange data with it. No binding is involved: any language that reads stdin and writes stdout works.

## When it is the right choice

- The code can crash. A segfault kills the child, not the Python process.
- The license forbids linking, for example GPL code in a proprietary program.
- The code needs another architecture or runtime, such as a 32-bit DLL from 64-bit Python.
- The code is a service in another language already, or should become one.

The cost is that every call serializes its data and crosses a process boundary. A pipe round trip takes microseconds; an in-process call takes nanoseconds.

## One call per process

```python
import json
import subprocess

result = subprocess.run(
    ["./mathtool", "sum"],
    input=json.dumps([1.0, 2.0, 3.5]),
    capture_output=True,
    text=True,
    check=True,       # raise CalledProcessError on a non-zero exit
    timeout=10,
)
print(json.loads(result.stdout))  # 6.5
```

Pass arguments as a list, never as a shell string built from input. A list needs no quoting and cannot be used for shell injection.

## A long-lived worker

Starting a process for each call costs milliseconds. For many calls, keep one worker and send it one JSON object per line:

```python
import json
import subprocess

worker = subprocess.Popen(
    ["./mathtool", "--serve"],
    stdin=subprocess.PIPE,
    stdout=subprocess.PIPE,
    text=True,
    bufsize=1,  # line buffered
)

def call(method, *args):
    worker.stdin.write(json.dumps({"method": method, "args": args}) + "\n")
    worker.stdin.flush()
    reply = json.loads(worker.stdout.readline())
    if "error" in reply:
        raise RuntimeError(reply["error"])
    return reply["result"]

print(call("add", 2, 3))
worker.stdin.close()
worker.wait()
```

The worker must flush stdout after each reply, or the `readline` call blocks.

## Larger systems

- **gRPC** or **Cap'n Proto**: typed schemas, generated clients in many languages, streaming.
- **ZeroMQ** or plain sockets: message passing without a schema.
- **`multiprocessing.shared_memory`** or memory-mapped files: share large arrays without copying. Use pipes only to send small control messages.
- The Language Server Protocol and the Model Context Protocol both use JSON-RPC over stdio, as the worker above does.
