"""Real-gateway bootstrap and sign-in helpers for the browser acceptance scripts.

The gateway has no static management credential in the browser: an operator opens
the one-time link from the startup log, creates the single administrator, then
signs in with a username and password. These helpers drive that flow against a
real `loimi` process; the contract fixture in `browser_test.py` keeps its own
cookie/CSRF state machine.

The stable ids used here (#bootstrap-*, #login-*, #sign-out) are part of the
v0.8.0 DOM contract (tests/webui/test_view_contract.py and the auth view keep
them) so the acceptance scripts do not depend on layout.
"""
from __future__ import annotations

import re
import time
from pathlib import Path

from browser_test import By, WebDriverWait
from selenium.webdriver.support import expected_conditions as EC

ADMIN_USERNAME = "admin"
# At least 15 characters, not in the embedded breached-password list.
ADMIN_PASSWORD = "loimi-e2e-admin-password-2026"
# The authenticated overview is the post-login landing page.
OVERVIEW_READY = '[data-view-id="V-05"][data-view-state="ready"]'

_BOOTSTRAP = re.compile(r"/bootstrap\?t=([A-Za-z0-9_-]+)")


def wait_for_bootstrap_token(log_path: Path, service=None, timeout: float = 10.0) -> str:
    """Read the one-time bootstrap token from the gateway startup log."""
    deadline = time.monotonic() + timeout
    text = ""
    while time.monotonic() < deadline:
        try:
            text = Path(log_path).read_text(errors="replace")
        except OSError:
            text = ""
        match = _BOOTSTRAP.search(text)
        if match:
            return match.group(1)
        if service is not None and service.poll() is not None:
            raise RuntimeError(f"gateway exited before printing a bootstrap link: {text[-800:]}")
        time.sleep(0.05)
    raise RuntimeError(f"gateway did not print a bootstrap link within {timeout}s: {text[-800:]}")


def _fill(driver, element_id: str, value: str) -> None:
    element = driver.find_element(By.ID, element_id)
    element.clear()
    element.send_keys(value)


def bootstrap_admin(driver, wait: WebDriverWait, url: str, token: str,
                    username: str = ADMIN_USERNAME, password: str = ADMIN_PASSWORD) -> None:
    """Open the one-time link, create the administrator and reach /login."""
    driver.get(f"{url}/bootstrap?t={token}")
    wait.until(EC.presence_of_element_located((By.ID, "bootstrap-username")))
    _fill(driver, "bootstrap-username", username)
    _fill(driver, "bootstrap-password", password)
    _fill(driver, "bootstrap-password-confirm", password)
    driver.find_element(By.ID, "bootstrap-submit").click()
    wait.until(lambda d: "/login" in d.current_url or d.find_elements(By.ID, "setup-complete-note")
               or d.find_elements(By.ID, "bootstrap-error"))
    if driver.find_elements(By.ID, "bootstrap-error"):
        raise AssertionError("bootstrap failed: " + driver.find_element(By.ID, "bootstrap-error").text)
    wait.until(EC.presence_of_element_located((By.ID, "login-username")))


def sign_in(driver, wait: WebDriverWait, ready_css: str | None = OVERVIEW_READY,
            username: str = ADMIN_USERNAME, password: str = ADMIN_PASSWORD) -> None:
    """Submit the login form and wait until it is gone or reports an error."""
    wait.until(EC.presence_of_element_located((By.ID, "login-username")))
    _fill(driver, "login-username", username)
    _fill(driver, "login-password", password)
    driver.find_element(By.ID, "login-submit").click()
    wait.until(lambda d: not d.find_elements(By.ID, "login-username")
               or d.find_elements(By.ID, "login-error"))
    if driver.find_elements(By.ID, "login-error"):
        raise AssertionError("login failed: " + driver.find_element(By.ID, "login-error").text)
    if ready_css is not None:
        wait.until(lambda d: d.find_elements(By.CSS_SELECTOR, ready_css))


def sign_in_if_needed(driver, wait: WebDriverWait, ready_css: str) -> None:
    """Sign in only when the open route renders the login form."""
    wait.until(lambda d: d.find_elements(By.ID, "login-username")
               or d.find_elements(By.CSS_SELECTOR, ready_css)
               or d.find_elements(By.ID, "login-error"))
    if driver.find_elements(By.ID, "login-username"):
        sign_in(driver, wait, ready_css)
    else:
        wait.until(lambda d: d.find_elements(By.CSS_SELECTOR, ready_css))


def ensure_admin(driver, wait: WebDriverWait, url: str, token: str) -> None:
    """Bootstrap the administrator once and leave the browser signed in."""
    bootstrap_admin(driver, wait, url, token)
    sign_in(driver, wait, ready_css=OVERVIEW_READY)


def sign_out(driver, wait: WebDriverWait) -> None:
    """Sign out through the shell and wait for the login form."""
    wait.until(EC.presence_of_element_located((By.ID, "sign-out")))
    driver.find_element(By.ID, "sign-out").click()
    wait.until(EC.presence_of_element_located((By.ID, "login-username")))
