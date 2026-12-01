"""Black-box regression tests. Only loopback peers; the production image contains no Python."""
import asyncio
import json
import os
import ssl
import subprocess
import tempfile
import unittest
import urllib.request
from pathlib import Path
from uuid import uuid4

from websockets.asyncio.server import serve


PRELUDE = """PROTOCOL PREAMBLE:
Version: 2.8

VIDEOHUB DEVICE:
Device present: true
Model name: Fixture
Friendly name: Studio A
Unique ID: fixture-id
Video inputs: 3
Video outputs: 2

INPUT LABELS:
0 Camera One
1 Camera Two

OUTPUT LABELS:
0 Monitor
1 Recorder

VIDEO OUTPUT ROUTING:
0 2
1 0

VIDEO OUTPUT LOCKS:
0 U
1 L

CONFIGURATION:
Take Mode: true

END PRELUDE:

""".encode()


def tls_context(directory, dns="localhost"):
    folder = Path(directory)
    def openssl(*arguments):
        subprocess.run(["openssl", *arguments], cwd=folder, capture_output=True, check=True)
    openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
            "-subj", "/CN=Local test CA", "-addext", "basicConstraints=critical,CA:TRUE",
            "-keyout", "ca.key", "-out", "ca.pem")
    openssl("req", "-new", "-newkey", "rsa:2048", "-nodes", "-subj", f"/CN={dns}",
            "-addext", f"subjectAltName=DNS:{dns}", "-keyout", "peer.key", "-out", "peer.csr")
    openssl("x509", "-req", "-in", "peer.csr", "-CA", "ca.pem", "-CAkey", "ca.key",
            "-copy_extensions", "copy", "-days", "1", "-out", "leaf.pem")
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(folder / "leaf.pem", folder / "peer.key")
    return folder / "ca.pem", context


def health(path):
    try:
        with urllib.request.urlopen("http://127.0.0.1:8080/" + path, timeout=1) as reply:
            return reply.status, reply.read()
    except urllib.error.HTTPError as error:
        with error:
            return error.code, error.read()


class SessionTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        directory = self.enterContext(tempfile.TemporaryDirectory())
        cert, context = tls_context(directory)
        self.routers, self.sites = asyncio.Queue(), asyncio.Queue()

        async def router(reader, writer):
            writer.write(PRELUDE[:7])
            await writer.drain()
            writer.write(PRELUDE[7:])
            await self.routers.put((reader, writer))

        async def site(ws):
            await self.sites.put(ws)
            await ws.wait_closed()

        device = await self.enterAsyncContext(await asyncio.start_server(router, "127.0.0.1", 0))
        backend = await self.enterAsyncContext(await serve(site, "127.0.0.1", 0, ssl=context))
        self.node = str(uuid4())
        env = dict(os.environ, VIDEOIPATH_URL=f"wss://localhost:{backend.sockets[0].getsockname()[1]}/x-driver/v1",
                   VIDEOIPATH_CA_BUNDLE=str(cert), VIDEOIPATH_NODE_ID=self.node,
                   VIDEOIPATH_TOKEN="synthetic-test", DRIVER_LOG_LEVEL="debug",
                   VIDEOHUB_HOST="127.0.0.1", VIDEOHUB_PORT=str(device.sockets[0].getsockname()[1]))
        binary = os.getenv("VIDEOHUB_TEST_BINARY", "./target/release/blackmagic-videohub")
        self.process = await asyncio.create_subprocess_exec(binary, env=env, stderr=asyncio.subprocess.PIPE, limit=2048)
        self.drain_logs = asyncio.Event()
        self.dropped_logs = asyncio.Event()
        self.drain_logs.set()
        self.logs = asyncio.create_task(self.capture_logs())
        self.addAsyncCleanup(self.stop)
        self.ws = await asyncio.wait_for(self.sites.get(), 8)
        self.reader, self.writer = await self.routers.get()
        self.addCleanup(self.writer.close)
        self.assertEqual(self.ws.request.headers["Authorization"], "Bearer synthetic-test")
        self.assertEqual(self.ws.request.path, "/x-driver/v1?node_id=" + self.node)
        # The server can enter its handler before the client has processed the HTTP 101.
        await self.request(0, "keepalive")
        await self.expect_reply(0, None)
        self.assertEqual(health("control")[0], 200)
        self.assertEqual(health("device")[0], 200)

    async def capture_logs(self):
        data = bytearray()
        while True:
            await self.drain_logs.wait()
            chunk = await self.process.stderr.read(2048)
            if not chunk:
                return data
            search_from = max(0, len(data) - 24)
            data.extend(chunk)
            if b'"dropped_log_records"' in data[search_from:]:
                self.dropped_logs.set()

    async def stop(self):
        self.drain_logs.set()
        if self.process.returncode is None:
            self.process.terminate()
        await asyncio.wait_for(self.process.wait(), 3)
        logs = (await self.logs).decode()
        self.assertNotIn("synthetic-test", logs)
        self.assertNotIn("Camera One", logs)
        self.assertNotIn("Secret Label", logs)
        self.assertEqual(self.process.returncode, 0, logs)
        version = (Path(__file__).resolve().parents[1] / "VERSION").read_text().strip()
        self.assertTrue(all(json.loads(line)["driver_version"] == version for line in logs.splitlines()))

    async def request(self, n, kind, data=None):
        await self.ws.send(json.dumps({"message_id": n, "message_type": kind, "data": data}))

    async def write(self, n, **values):
        await self.request(n, "set_dynamic_values", {"values": values})

    async def receive(self):
        return json.loads(await asyncio.wait_for(self.ws.recv(), 3))

    async def expect_reply(self, n, data):
        reply = await self.receive()
        self.assertEqual((reply["message_id"], reply["data"]), (n, data))

    async def command(self, expected):
        raw = await asyncio.wait_for(self.reader.readuntil(b"\n\n"), 1.5)
        self.assertEqual(raw.decode(), expected + "\n\n")

    async def test_reads_ordering_independent_updates_catalog_and_recovery(self):
        await self.request(1, "get_structure")
        catalog = (await self.receive())["data"]
        self.assertEqual(catalog["modules"][0]["receivers"][2], {
            "id": "input-3", "label": "SDI Input 3", "topology_info": {"format_type": None}})
        await self.write(2, **{"input-1-label": "Secret Label"})
        await self.command("INPUT LABELS:\n0 Secret Label")
        await self.write(3, **{"input-1-label": "Second"})
        self.writer.write(b"VIDEO OUTPUT LOCKS:\n1 U\n\n")
        self.assertEqual((await self.receive())["data"]["values"], {"output-2-lock-state": "Unlocked"})
        await self.request(4, "get_dynamic_values", {"ids": ["input-1-label", "missing"]})
        await self.expect_reply(4, {"input-1-label": "Camera One"})
        ping = {"message_id": 5, "message_type": "keepalive", "data": None, "future_field": "keep"}
        await self.ws.send(json.dumps(ping))
        self.assertEqual(await self.receive(), ping)
        self.writer.write(b"INPUT LABELS:\n0 Secret Label\n\nACK\n\n")
        await self.expect_reply(2, {})
        self.assertEqual((await self.receive())["data"]["values"], {"output-2-source-label": "Secret Label"})
        await self.command("INPUT LABELS:\n0 Second")
        self.writer.write(b"ACK\n\nINPUT LABELS:\n0 Second\n\n")
        await self.expect_reply(3, {})
        self.assertEqual((await self.receive())["data"]["values"], {"output-2-source-label": "Second"})
        await self.request(6, "get_structure")
        self.assertEqual((await self.receive())["data"]["modules"][0]["receivers"][0]["label"], "Second")
        self.writer.write(b"INPUT LABELS:\n2 Third\n\n")
        await asyncio.wait_for(self.ws.wait_closed(), 2)
        self.assertEqual(self.ws.close_code, 1000)
        self.ws = await asyncio.wait_for(self.sites.get(), 1)
        await self.request(7, "get_structure")
        self.assertIn("input-3-label", (await self.receive())["data"]["dynamic_values"])
        await self.ws.close()
        async with asyncio.timeout(1):
            while health("control")[0] == 200:
                await asyncio.sleep(.01)
        self.assertEqual(health("device")[0], 200)
        self.writer.close()
        async with asyncio.timeout(1):
            while health("device")[0] == 200:
                await asyncio.sleep(.01)
        self.assertEqual(json.loads(health("device")[1]), {"state": "disconnected"})
        self.ws = await asyncio.wait_for(self.sites.get(), 5)
        _, writer = await self.routers.get()
        self.addCleanup(writer.close)
        await self.request(8, "get_dynamic_values", {"ids": ["input-1-label"]})
        await self.expect_reply(8, {"input-1-label": "Camera One"})

    async def test_nak_partial_readback_filtered_feedback_and_mismatch(self):
        await self.write(1, **{"input-1-label": "Reject", "output-1-source": 2})
        await self.command("INPUT LABELS:\n0 Reject")
        self.writer.write(b"NAK\n\n")
        await self.command("VIDEO OUTPUT ROUTING:\n0 1")
        self.writer.write(b"VIDEO OUTPUT ROUTING:\n1 2\n\nACK\n\n")
        await self.command("VIDEO OUTPUT ROUTING:")
        self.writer.write(b"ACK\n\nVIDEO OUTPUT ROUTING:\n0 1\n1 2\n\n")
        await self.expect_reply(1, {"input-1-label": "Videohub rejected the command (NAK)"})
        await self.write(2, **{"output-1-source": 1})
        await self.command("VIDEO OUTPUT ROUTING:\n0 0")
        self.writer.write(b"ACK\n\nVIDEO OUTPUT ROUTING:\n0 1\n\n")
        await self.command("VIDEO OUTPUT ROUTING:")
        self.writer.write(b"ACK\n\nVIDEO OUTPUT ROUTING:\n0 1\n1 2\n\n")
        await self.expect_reply(2, {"output-1-source": "Videohub readback differs from request"})

    async def test_query_requires_a_complete_block_after_its_ack(self):
        await self.write(1, **{"output-1-source": 2})
        await self.command("VIDEO OUTPUT ROUTING:\n0 1")
        self.writer.write(b"ACK\n\n")
        await self.command("VIDEO OUTPUT ROUTING:")
        self.writer.write(b"VIDEO OUTPUT ROUTING:\n0 1\n1 0\n\nACK\n\n"
                          b"VIDEO OUTPUT ROUTING:\n0 1\n\n"
                          b"VIDEO OUTPUT ROUTING:\n0 1\n0 1\n\n")
        # A fresh read shows the partial update was processed; the pending write
        # must still wait for the full, post-ACK response.
        async with asyncio.timeout(1):
            n = 2
            while True:
                await self.request(n, "get_dynamic_values", {"ids": ["output-1-source"]})
                reply = await self.receive()
                self.assertEqual(reply["message_id"], n)
                if reply["data"] == {"output-1-source": 2}:
                    break
                n += 1
        await self.request(n + 1, "keepalive")
        await self.expect_reply(n + 1, None)
        self.writer.write(b"VIDEO OUTPUT ROUTING:\n0 2\n1 0\n\nVIDEO OUTPUT ROUTING:\n0 1\n\n")
        await self.expect_reply(1, {"output-1-source": "Videohub readback differs from request"})

    async def test_query_nak_reports_uncertainty_and_does_not_replay(self):
        await self.write(1, **{"output-1-source": 2})
        await self.command("VIDEO OUTPUT ROUTING:\n0 1")
        self.writer.write(b"ACK\n\n")
        await self.command("VIDEO OUTPUT ROUTING:")
        self.writer.write(b"NAK\n\n")
        await self.expect_reply(1, {"output-1-source": "Write acknowledged; readback rejected and outcome not confirmed"})
        await self.write(2, **{"input-1-label": "New"})
        await self.command("INPUT LABELS:\n0 New")
        self.writer.write(b"ACK\n\nINPUT LABELS:\n0 New\n\n")
        await self.expect_reply(2, {})

    async def test_change_after_readback_is_published_after_success(self):
        await self.request(1, "get_structure")
        await self.receive()
        await self.write(2, **{"output-1-source": 2})
        await self.command("VIDEO OUTPUT ROUTING:\n0 1")
        self.writer.write(b"ACK\n\n")
        await self.command("VIDEO OUTPUT ROUTING:")
        self.writer.write(b"ACK\n\nVIDEO OUTPUT ROUTING:\n0 1\n1 0\n\n"
                          b"VIDEO OUTPUT ROUTING:\n0 2\n\n")
        await self.expect_reply(2, {})
        delta = await self.receive()
        self.assertEqual(delta["data"]["values"]["output-1-source"], 3)

    async def test_batch_rows_and_preserve_cross_table_order(self):
        await self.write(1, **{"input-1-label": "New One", "input-2-label": "New Two",
                               "output-1-lock-owned": True, "output-1-source": 2})
        await self.command("INPUT LABELS:\n0 New One\n1 New Two")
        self.writer.write(b"ACK\n\nINPUT LABELS:\n0 New One\n1 Camera Two\n\n")
        await self.command("INPUT LABELS:")
        self.writer.write(b"ACK\n\nINPUT LABELS:\n0 New One\n1 Camera Two\n2 \n\n")
        await self.command("VIDEO OUTPUT LOCKS:\n0 O")
        self.writer.write(b"ACK\n\nVIDEO OUTPUT LOCKS:\n0 O\n\n")
        await self.command("VIDEO OUTPUT ROUTING:\n0 1")
        self.writer.write(b"ACK\n\nVIDEO OUTPUT ROUTING:\n0 1\n\n")
        await self.expect_reply(1, {"input-2-label": "Videohub readback differs from request"})

    async def test_buffered_keepalive_burst(self):
        for n in range(1, 101):
            await self.request(n, "keepalive")
        for n in range(1, 101):
            await self.expect_reply(n, None)

    async def test_stalled_stderr_does_not_block_control(self):
        self.drain_logs.clear()
        try:
            async with asyncio.timeout(5):
                for n in range(1, 1501):
                    await self.request(n, "keepalive")
                    await self.expect_reply(n, None)
            self.assertEqual(health("control")[0], 200)
        finally:
            self.drain_logs.set()
        await asyncio.wait_for(self.dropped_logs.wait(), 2)

    async def test_validation_noops_scope_and_no_error_loops(self):
        await self.write(1, **{"output-2-lock-owned": False, "output-2-source": 1, "take-mode": False,
                               "unknown": 1, "output-1-source": 3.0})
        failures = (await self.receive())["data"]
        self.assertEqual(set(failures), {"output-2-lock-owned", "output-2-source", "take-mode", "unknown"})
        await self.request(None, "error", "private remote detail")
        await self.request(2, "get_dynamic_values", {"ids": []})
        await self.expect_reply(2, {})
        for n, kind, data in [(3, "get_dynamic_values", {"location": {"module_id": "sdi"}}),
                              (4, "set_dynamic_values", False), (5, "get_sender_sdp", {})]:
            await self.request(n, kind, data)
            reply = await self.receive()
            self.assertEqual((reply["message_id"], reply["message_type"]), (n, "error"))
        await self.request(6, "alarms")
        await self.expect_reply(6, [])
        with self.assertRaises(TimeoutError):
            await asyncio.wait_for(self.reader.read(1), .1)

    async def test_overflow_timeout_no_replay_and_backend_cancellation(self):
        await self.write(1, **{"output-1-source": 1})
        await self.command("VIDEO OUTPUT ROUTING:\n0 0")
        for n in range(2, 7):
            await self.write(n, **{"output-1-source": 2})
        await self.expect_reply(6, "Device write queue full; request not sent")
        # Withhold ACK. The old socket must close before any later command can use it.
        self.assertEqual(await asyncio.wait_for(self.reader.read(), 3), b"")
        self.ws = await asyncio.wait_for(self.sites.get(), 5)
        self.reader, writer = await self.routers.get()
        self.addCleanup(writer.close)
        with self.assertRaises(TimeoutError):
            await asyncio.wait_for(self.reader.read(1), .1)
        await self.write(7, **{"output-1-label": "Delayed"})
        await self.command("OUTPUT LABELS:\n0 Delayed")
        await self.ws.close()
        self.assertEqual(await asyncio.wait_for(self.reader.read(), 1), b"")

    async def test_heartbeat_loss(self):
        self.assertEqual(await asyncio.wait_for(self.reader.readuntil(b"\n\n"), 12), b"PING:\n\n")
        self.assertEqual(await asyncio.wait_for(self.reader.read(), 3), b"")
        self.assertEqual(health("device")[0], 503)
