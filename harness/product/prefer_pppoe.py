#!/usr/bin/env python3
"""Verify client preference across PPPoE loss and redial in isolated KVM."""
import dual_pppoe_redial as redial
from dual_pppoe_redial import dual, replace_once


def main():
    redial.REDIAL = replace_once(redial.REDIAL, "python3 /wait.py single",
        """python3 /wait.py single
ip -4 rule show | python3 -c 'import sys; rules=sys.stdin.read(); assert "21001:" in rules and "lookup 41001" in rules and "21000:" not in rules, rules'""")
    dual.INIT = replace_once(dual.INIT, "echo NO_RETURN_ROUTE", """echo NO_RETURN_ROUTE
rules=$(ip -4 rule show)
routes=$(ip -4 route show table all)""")
    dual.INIT = replace_once(dual.INIT, "echo CLEAN_ACTIVE", """
test "$(ip -4 rule show)" = "$rules"
test "$(ip -4 route show table all)" = "$routes"
echo CLEAN_ACTIVE""")

    # Apply after the redial fixture generates the config and phased probe.
    check = dual.check_guest_runtime

    def configure(root):
        config = root / "active.kdl"
        config.write_text(replace_once(config.read_text(), 'uplink "link0" {',
                                       'uplink "link0" {\nprefer-client "10.14.0.100"'))
        config.write_text(replace_once(config.read_text(), 'uplink "link1" {',
                                       'uplink "link1" {\nprefer-client "10.14.0.101"'))
        probe = root / "probe.py"
        probe.write_text(replace_once(probe.read_text(), "else all(counts)",
                                      "else counts == [64, 0]"))
        check(root)

    dual.check_guest_runtime = configure
    redial.main()


if __name__ == "__main__":
    main()
