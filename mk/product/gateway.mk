# Rust production backend: public core, HTTP API, and CLI seams.
CARGO ?= cargo
.PHONY: product-test product-help packaging-test
packaging-test: loimi-single
	TMPDIR="$(CURDIR)/target" sh packaging/test-install.sh target/release/loimi

product-test:
	$(CARGO) test --locked -p loimi-core -p loimi
.PHONY: loimi-single
loimi-single: webui-build
	$(CARGO) build --locked --release -p loimi
	sha256sum target/release/loimi >target/loimi-single.sha256

.PHONY: product-single-test product-vm-proxy-test
product-vm-proxy-test: loimi-single
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/proxy_smoke.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/source_proxy.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/probe_revoke.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/late_dns.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/fake_revoke.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/strict_affinity.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/deny_fake.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/dns_view.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/manage_subscriptions.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/node_interval.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/node_resolver_wan0.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/stale_refresh.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/node_resolver.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/cache_failure.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/account_proxy.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/resource_proxy.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/dns_proxy.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/chain_proxy.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/reload_proxy.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/retire_flow.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/borrow_health.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/pool_recovery.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/resource_pair.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/response_revoke.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/bootstrap_scope.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/dns_response.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/dns_stale.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/dns_stale_cap.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/dns_negative_scope.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/dns_fixed.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/dns_tls.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/dns_tls_proof.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/dns_tls_failures.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/config_conflicts.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/include_proxy.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/partial_close.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/group_race.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/manage_race.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/account_fields.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/dial_health.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/late_reverse.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/wan_proxy_mtu.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/probe_cancel.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/late_health.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/late_stop.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/late_socks.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/late_chain.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/late_vless.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/check_pause.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/check_udp.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/node_check.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/export_scope.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/decision_dns.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/decision_scope.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/node_dns_recovery.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/dial_failure.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/dial_cycle.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/dial_zero.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/late_stream.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/guard_restart.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/guard_foreign.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/wan_entry.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/udp_late.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/revision_swap.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/cross_health.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/dns_ttl_cap.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/nested_revoke.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/quic_scope.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/tls_scope.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/secret_scope.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/source_port.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/exclude_address.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/dual_tcp_health.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/dual_udp_health.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/name_collision.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/exclude_port.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/exclude_source_port.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/udp_dscp.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/dual_connect.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/vless_swap.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/dns_scope_cache.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/probe_fairness.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/uri_mptcp.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/dns_local_source.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/chain_refusal.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/dns_revoke_retry.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/host_scope.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/feed_reject.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/feed_structured.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/dns_silence.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/feed_matrix.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/dns_bootstrap.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/edit_isolation.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/fake_lease.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/identity_binding.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/target_proof.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/parse_outcome.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/idle_dns.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/fake_reboot.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/parallel_feeds.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/udp_reload.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/cache_cold_boot.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/cache_selected_boot.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/cache_revoked_boot.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/credential_proxy.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/fake_proxy.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/delegated_proxy.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/quic_split.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/deny_fallback.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/revoke_pending.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/geo_attr.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/account_pending.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/chain_udp.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/shared_dns.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/mptcp.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/mptcp_bound.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/mptcp_failover.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/mark_overlap.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/proxy_tcx.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/proxy_device.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/client_dns.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/node_dns_retry.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/cache_busy.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/cache_enospc.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/cache_corrupt.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/control_busy.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/fake_busy.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/dual_dns_failure.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"

product-single-test: product-vm-proxy-test packaging-test webui-package product-vm-wan-test product-vm-deployment-test product-vm-ownct-load product-wan-isolation
	$(PYTHON) -B tests/single_boot.py target/release/loimi
	$(WEBUI_VENV_PYTHON) -B tests/webui/single_binary.py --binary target/release/loimi
	$(WEBUI_VENV_PYTHON) -B tests/webui/package_browser.py
	LOIMI_TEST_BINARY="$(CURDIR)/target/release/loimi" $(WEBUI_VENV_PYTHON) -B tests/webui/wan_browser.py
	$(WEBUI_VENV_PYTHON) -B tests/webui/multi_browser.py
	sha256sum -c target/loimi-single.sha256

product-help:
	@printf '%s\n' \
	  '  make loimi-single          Build release loimi with embedded WebUI and ownct' \
	  '  make product-single-test   Verify the release payload across installation, KVM and Chrome' \
	  '  make product-test            Run core and public HTTP/CLI tests for the shipped binary' \
	  '  make product-vm-wan-test    Exercise ownct NAT and WAN protocols in KVM' \
	  '  make packaging-test           Check staged installation and failed upgrades'
