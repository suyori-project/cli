"""Single-use stack. The host publishes no ports and passes no credential arguments."""

import os
import re
import secrets
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
POSTGRES = (
    "docker.io/library/postgres@sha256:84962f84a57fd2e6333de040999ad81cb6497e10bbf428579955fec06c5db325"
)
CORE = os.environ.get(
    "CORE_IMAGE",
    "ghcr.io/suyori-project/core@sha256:3b3874b6bc90764a5cd66e9f5e20ad6457b0fd3c0cd683e53d1e09a0c6ab03e6",
)
RUNNER = os.environ.get(
    "RUNNER_IMAGE",
    "ghcr.io/suyori-project/plugin-runner@sha256:e4347718635842b7a0552da6c280134720deec12a303247fcd9d946d20d6d0c9",
)
WEB = os.environ.get(
    "WEB_IMAGE",
    "ghcr.io/suyori-project/client-web@sha256:f73f9568443e84531f08d2c50101e27c2cbed2f002f13a2491ed37b1454e1e7f",
)


def protect(root, name, value, mode=0o600):
    path = root / name
    path.write_text(value)
    path.chmod(mode)


def certificates(root):
    def openssl(*args):
        subprocess.run(["openssl", *args], check=True, cwd=root, capture_output=True, timeout=20)

    gen = ("-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes")
    openssl(
        "req",
        "-x509",
        *gen,
        "-days",
        "2",
        "-subj",
        "/CN=CLI Test CA",
        "-addext",
        "basicConstraints=critical,CA:TRUE",
        "-addext",
        "keyUsage=critical,keyCertSign,cRLSign",
        "-out",
        "ca.crt",
        "-keyout",
        "ca.key",
    )
    for name in ("postgres", "edge"):
        openssl(
            "req", "-new", *gen, "-subj", f"/CN={name}", "-out", "server.csr", "-keyout", f"{name}/server.key"
        )
        protect(root, "ext", f"subjectAltName=DNS:{name}\nextendedKeyUsage=serverAuth\n")
        openssl(
            "x509",
            "-req",
            "-in",
            "server.csr",
            "-days",
            "1",
            "-extfile",
            "ext",
            "-CA",
            "ca.crt",
            "-CAkey",
            "ca.key",
            "-CAcreateserial",
            "-out",
            f"{name}/server.crt",
        )
    for name in ("edge", "core"):
        shutil.copyfile(root / "ca.crt", root / name / "ca.crt")


def prepare(root):
    for name in ("core", "edge", "postgres", "runner"):
        (root / name).mkdir()
    certificates(root)
    for name in ("owner", "guest", "ops", "wrong", "client_secret", "code"):
        protect(root / "edge", name, secrets.token_hex(32))
    shutil.copyfile(root / "edge/client_secret", root / "runner/client_secret")
    password = secrets.token_hex(32)
    protect(root / "postgres", "password", password)
    protect(
        root / "core",
        "postgres_dsn",
        f"postgres://suyori:{password}@postgres:5432/suyori?sslrootcert=/run/core/ca.crt",
    )
    for name in ("key", "kek"):
        protect(root / "core", name, secrets.token_hex(32))
    for name in ("core", "runner"):
        shutil.copyfile(HERE / ("server.yaml" if name == "core" else "runner.yaml"), root / name / "config")
        # Core and the runner execute as unprivileged users. Only these
        # mounts under a private temporary parent are readable by them.
        (root / name).chmod(0o755)
        for file in (root / name).iterdir():
            file.chmod(0o644)


def wait_for(predicate, description):
    deadline = time.monotonic() + 70
    while time.monotonic() < deadline:
        if predicate():
            return
        time.sleep(1)
    raise RuntimeError(f"timeout waiting for {description}")


class Stack:
    def __init__(self, engine):
        if engine not in ("docker", "podman"):
            raise ValueError("choose docker or podman")
        for ref in (CORE, RUNNER, WEB):
            if not re.fullmatch(r"[a-z0-9][a-z0-9._:/-]+@sha256:[0-9a-f]{64}", ref):
                raise ValueError("use pinned container digests")
        self.engine = engine
        self.prefix = "cli-" + secrets.token_hex(6)
        self.image = "localhost/" + self.prefix
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)
        self.containers = []

    def __enter__(self):
        return self

    def __exit__(self, *args):
        for name in reversed(self.containers):
            self.run("rm", "-fv", name, check=False)
        self.run("network", "rm", self.prefix, check=False)
        self.run("image", "rm", self.image, check=False)
        self.temporary.cleanup()

    def run(self, *args, stdin=None, check=True, timeout=100):
        result = subprocess.run(
            [self.engine, *args], check=False, input=stdin, timeout=timeout, capture_output=True
        )
        if check and result.returncode:
            raise RuntimeError(f"container {args[0]} failed")
        return result

    def name(self, service):
        return self.prefix + "-" + service

    def launch(self, service, *args):
        name = self.name(service)
        if name not in self.containers:
            self.containers.append(name)
        self.run(
            "run",
            "-d",
            "--name",
            name,
            "--network",
            self.prefix,
            "--network-alias",
            service,
            *args,
            timeout=180,
        )

    def execute(self, *args, check=True):
        return self.run("exec", self.name("edge"), *args, check=check)

    def sql(self, statement):
        return (
            self.run(
                "exec",
                "-i",
                self.name("postgres"),
                "psql",
                "-XqAt",
                "-v",
                "ON_ERROR_STOP=1",
                "-U",
                "suyori",
                "-d",
                "suyori",
                stdin=statement.encode(),
            )
            .stdout.decode()
            .strip()
        )

    def postgres(self):
        self.launch(
            "postgres",
            "-v",
            f"{self.root}/postgres:/run/postgres:ro",
            "-e",
            "POSTGRES_USER=suyori",
            "-e",
            "POSTGRES_DB=suyori",
            "-e",
            "POSTGRES_PASSWORD_FILE=/run/postgres/password",
            POSTGRES,
            "/bin/sh",
            "-ec",
            """
                        cp /run/postgres/server.key /tmp/server.key
                        chmod 0600 /tmp/server.key
                        chown postgres:postgres /tmp/server.key
                        exec docker-entrypoint.sh postgres -c ssl=on \
                          -c ssl_cert_file=/run/postgres/server.crt -c ssl_key_file=/tmp/server.key
                    """,
        )
        wait_for(
            lambda: (
                self.run(
                    "exec",
                    self.name("postgres"),
                    "pg_isready",
                    "-h",
                    "127.0.0.1",
                    "-U",
                    "suyori",
                    check=False,
                ).returncode
                == 0
            ),
            "TLS PostgreSQL",
        )

    def ready(self, endpoint):
        probe = "import urllib.request as r; r.urlopen('http://" + endpoint + "',timeout=3)"
        wait_for(lambda: self.execute("python3", "-c", probe, check=False).returncode == 0, endpoint)

    def core(self):
        self.launch("core", "-v", f"{self.root}/core:/run/core:ro", CORE, "--config", "/run/core/config")
        self.ready("core:8080/readyz")
        assert (
            self.sql(
                "SELECT bool_and(ssl) FROM pg_stat_ssl JOIN pg_stat_activity USING(pid) WHERE client_addr IS NOT NULL"
            )
            == "t"
        )

    def start(self):
        prepare(self.root)
        # No runtime inputs or credentials enter the build context.
        subprocess.run(
            [self.engine, "build", "-t", self.image, "-f", str(HERE / "Dockerfile"), "."],
            check=True,
            timeout=720,
        )
        self.run("network", "create", "--internal", self.prefix)
        self.launch("edge", "-v", f"{self.root}/edge:/run/edge:ro", self.image)
        self.postgres()
        self.launch(
            "runner",
            "-v",
            f"{self.root}/runner/client_secret:/run/client_secret:ro",
            "-v",
            f"{self.root}/runner/config:/run/config:ro",
            "-e",
            "SUYORI_RUNNER_CONFIG=/run/config",
            RUNNER,
        )
        self.ready("runner:50051/healthz")
        self.core()
        self.launch("web", "-e", "SUYORI_CORE_UPSTREAM=core:8080", WEB)
        self.ready("web:8080/healthz")

    def wipe(self):
        # Both containers and PostgreSQL's anonymous data volume belong to
        # this random network only. The CLI container retains its archives.
        self.run("rm", "-fv", self.name("core"), self.name("postgres"))
        self.postgres()
        self.core()
        # Drop the gateway’s cached DNS entry for the old Core container.
        self.run("restart", self.name("web"))
        self.ready("web:8080/healthz")
        for table in ("profiles", "library_entries", "canonical_media", "user_sessions"):
            assert self.sql(f"SELECT count(*) FROM {table}") == "0"
