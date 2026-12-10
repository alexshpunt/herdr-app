"""Print identities and booleans only; no environment values outside the allowlist."""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

root = Path(sys.argv[1]).resolve(strict=True)
_ = subprocess.run(['/bin/bash', str(root / '../../scripts/fixture-path.sh'), str(root),
                os.environ.get('HC_SESSION', '')], check=True)
expected = {
    "HERDR_APP_HOME": root / "app", "HOME": root / "home", "USERPROFILE": root / "home",
    "PI_CODING_AGENT_DIR": root / "agent", "XDG_CONFIG_HOME": root / "config",
    "XDG_STATE_HOME": root / "state", "XDG_RUNTIME_DIR": root / "runtime",
    "XDG_DATA_HOME": root / "data", "APPDATA": root / "appdata",
    "TMPDIR": root / "tmp", "HC_SOCKET": root / "runtime" / "core.sock",
}
assert all(os.environ.get(key) == str(path) for key, path in expected.items()), "private path mismatch"
assert Path.home() == root / "home", "unexpected process home"
assert os.environ["PATH"].split(os.pathsep)[0] == str(root / "bin")
assert os.environ.get("PI_OFFLINE") == "1"
agent_auth = root / "agent" / "auth.json"
home_auth = root / "home" / ".pi" / "agent" / "auth.json"
auth = agent_auth.exists() or home_auth.exists()
allow_empty = sys.argv[2:] == ["--allow-empty-auth"]
creds = any(re.search(r"TOKEN|SECRET|PASSWORD|PASSWD|CREDENTIAL|API_KEY|PRIVATE_KEY|SSH_AUTH_SOCK", key, re.I) for key in os.environ)
empty_agent_auth = agent_auth.is_file() and not agent_auth.is_symlink() and json.loads(agent_auth.read_bytes()) == {}
assert not creds and not home_auth.exists() and (not auth or (allow_empty and empty_agent_auth)), "fixture is not credential-free"
pi = shutil.which("pi")
assert pi is not None and pi == str(root / "bin" / "pi")
output = subprocess.check_output([pi], text=True).strip()
assert output == "fixture-pi-wsl-inert"
print(json.dumps({
    "session": os.environ.get("HC_SESSION"),
    "inertAgents": True,
    "paths": {key: str(path) for key, path in expected.items()},
    "firstPath": str(root / "bin"), "offline": True,
    "authFilePresent": auth, "emptyAgentAuth": empty_agent_auth,
    "credentialsPresent": creds, "pi": pi, "stub": output,
}))
