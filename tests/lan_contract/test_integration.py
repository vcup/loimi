"""Cross-contract regression tests, independent of host networking."""
import unittest
from dataclasses import replace

import lan_cases as lan


class ContractIntegrationTests(unittest.TestCase):
    def test_book_and_frame_agree_through_quarantine_and_expiry(self):
        # DISCOVER selects the first free address after quarantine.
        seed = replace(lan.lease_initial(), persisted=(("client-a", "pool-1", "bound", 4),))
        book = lan.lease_step(seed, {"kind": "lease_open", "outcome": "ok"})
        (record,) = book.leases
        client, address, status, deadline = record
        wire = replace(lan.wire_initial(), lease=(status, address, deadline))
        for operation, frame, reply in (
            ("decline", "decline", "none"),
            ("offer", "discover", "none"),
            ("request", "request", "nak"),
            ("advance", "advance", "none"),
            ("offer", "discover", "offer"),
            ("request", "request", "ack"),
        ):
            with self.subTest(operation=operation, now=book.now):
                args = {"address": address, "client": client, "save": "ok"}
                if operation == "advance":
                    args = {"now": 1}
                book = lan.lease_step(book, dict(args, kind="lease_" + operation))
                wire = lan.wire_step(wire, dict(args, kind=frame))
                self.assertEqual(wire.last_reply, reply)
                state, ip, expiry = wire.lease
                self.assertEqual(book.leases, ((client, ip, state, expiry),))
                self.assertEqual(book.persisted, book.leases)

    def test_every_reachable_state_and_every_initial_event(self):
        # Check each edge of the shortest-path tree, including transient states.
        for half in lan.HALVES:
            with self.subTest(domain=half.name):
                events, paths = lan.half_space(half)
                def key(trace):
                    return tuple(tuple(sorted(event.items())) for event in trace)
                states = {key(path): state for state, path in paths.items()}
                for expected, trace in paths.items():
                    if not trace:
                        continue
                    before = states[key(trace[:-1])]
                    actual = half.step(before, trace[-1])
                    self.assertEqual(actual, expected, trace)
                    self.assertFalse(half.check(before, trace[-1], actual), trace)
                for event in events:
                    before = half.initial()
                    actual = half.step(before, event)
                    self.assertEqual(actual, half.oracle(before, event), event)
                    self.assertFalse(half.check(before, event, actual), event)
