"""Black-box TLS checks. Each operation starts a fresh CLI process."""

import hashlib
import json
import sys
import uuid
from concurrent.futures import ThreadPoolExecutor

from runtime import CORE, Stack, wait_for

OWNER, GUEST, MAIN, EXTRA, FOREIGN, MEDIA, EPISODE = [str(uuid.uuid4()) for _ in range(7)]
FULL, SINGLE = "/tmp/user.tar.zst", "/tmp/profile.tar.zst"
CA = "file:///run/edge/ca.crt"
BULK_NOTES = 512


def checkpoint(text):
    print("PASS " + text, flush=True)


def credentials(stack, user, name, role):
    session = (stack.root / "edge" / name).read_bytes()
    digest = hashlib.sha256(session).hexdigest()
    stack.sql(f"""
        INSERT INTO users(user_id,identity_plugin_id,external_subject,username,display_name,roles)
        VALUES ('{user}','identity_oidc','{user}','{name}','Viewer',ARRAY['{role}']);
        INSERT INTO user_sessions(session_id,user_id,identity_plugin_id,access_token_hash,expires_at)
        VALUES (gen_random_uuid(),'{user}','identity_oidc',decode('{digest}','hex'),now()+interval '1 hour');
    """)


def seed(stack):
    credentials(stack, OWNER, "owner", "family")
    credentials(stack, GUEST, "guest", "member")
    stack.sql(f"""
        BEGIN;
        INSERT INTO profiles(profile_id,user_id,name,is_default) VALUES
            ('{MAIN}','{OWNER}','Main',true), ('{EXTRA}','{OWNER}','Second',false),
            ('{FOREIGN}','{GUEST}','Guest',true);
        INSERT INTO canonical_media(canonical_id,domain,primary_title,total_episodes)
            VALUES ('{MEDIA}','anime','Test Pattern',3);
        INSERT INTO media_external_ids(canonical_id,provider,domain,external_value,source_plugin_id)
            VALUES ('{MEDIA}','anilist','anime','101','metadata_anilist');
        INSERT INTO canonical_episodes(canonical_episode_id,canonical_media_id,kind,season_number,episode_number)
            VALUES ('{EPISODE}','{MEDIA}','regular',1,1);
        INSERT INTO library_entries(profile_id,canonical_media_id,status,progress_count,notes,custom_lists)
            SELECT '{MAIN}','{MEDIA}','watching',1,
              string_agg(replace(gen_random_uuid()::text,'-',''),''), ARRAY['Films','Rain']
              FROM generate_series(1,5000);
        INSERT INTO watched_episodes(profile_id,canonical_media_id,canonical_episode_id,position_seconds,duration_seconds,completed)
            VALUES ('{MAIN}','{MEDIA}','{EPISODE}',99,100,true);
        INSERT INTO playback_traces(trace_id,selected_mode,selected_source_plugin_id,decisions_json)
            VALUES (gen_random_uuid(),'direct_stream','source_http',
            '[{{"step":"direct_play","candidate_id":"sample","outcome":"selected","reason":"compatible"}}]');
        COMMIT;
    """)


class Checks(Stack):
    def cli(self, *command, auth=None, trust=True, url=None, success=True, text=False):
        first = command[0]
        args = ["suyori", *command]
        if first not in ("validate", "verify-export"):
            public = first in ("export", "import") or command[:2] == ("sync", "trigger")
            args.extend(
                [
                    "--api-url" if public else "--ops-url",
                    url or ("https://edge:8443" if public else "https://edge:9443"),
                ]
            )
            if auth is None:
                auth = "owner" if public else "ops"
            if auth:
                args.extend(["--bearer-token-file", "file:///run/edge/" + auth])
            if trust:
                args.extend(["--ca-file", CA])
        if not text:
            args.append("--json")
        result = self.execute(*args, check=False)
        for name in ("owner", "guest", "wrong", "ops", "client_secret", "code"):
            value = (self.root / "edge" / name).read_bytes()
            if value in result.stdout + result.stderr:
                raise AssertionError("sensitive output")
        if success != (result.returncode == 0):
            raise AssertionError(f"unexpected {first} exit status {result.returncode}")
        if not success:
            assert not result.stdout and result.stderr
            return result.stderr
        assert not result.stderr
        return result.stdout.decode() if text else json.loads(result.stdout)

    def validate_config(self):
        # The healthy Core process started with the exact same valid document.
        report = self.cli("validate", "/run/edge/server.yaml")
        assert report["valid"] is True and report["kind"] == "ServerConfig"

        # JSON Schema considers 100.0 integral, but Core requires integer notation.
        error = self.cli("validate", "/run/edge/invalid.yaml", success=False)
        assert b"discovery_cache_ttl_seconds" in error and b"integer notation" in error
        rejected = self.run(
            "run",
            "--rm",
            "--network=none",
            "--read-only",
            "-v",
            f"{self.root}/edge/invalid.yaml:/run/config:ro",
            CORE,
            "--config",
            "/run/config",
            check=False,
        )
        output = rejected.stdout + rejected.stderr
        assert rejected.returncode == 1 and b"failed loading config" in output
        assert b"validation_marker" not in error + output
        checkpoint("CLI and Core agree on discovery TTLs and omit the profile name from errors")

    def operations(self):
        assert len(self.cli("status")["backends"]) == 6
        assert self.cli("plugins")["plugins"][0]["id"] == "library_anilist"
        assert self.cli("config")["redacted_yaml"]
        assert not self.cli("conflicts")["conflicts"]
        assert self.cli("sync")["trackers"][0]["plugin_id"] == "library_anilist"
        assert "library_anilist" in self.cli("sync", text=True)
        trace = self.cli("traces", "--limit", "1")["traces"][0]
        assert trace["selected_mode"] == "direct_stream" and trace["decisions"][0]["outcome"] == "selected"
        assert "compatible" in self.cli("traces", text=True)
        for method in ("status", "plugins", "config", "conflicts", "sync", "traces"):
            self.cli(method, auth="wrong", success=False)
        self.cli("status", auth="", success=False)
        self.cli("traces", trust=False, success=False)
        self.cli("sync", url="https://localhost:9443", success=False)
        checkpoint(
            "authenticated TLS Ops status, plugin, config, conflict, tracker and playback trace queries"
        )

        self.execute("python3", "/fixture/link.py", EXTRA)
        wait_for(
            lambda: (
                self.sql("SELECT count(*) FROM profile_tracker_links WHERE last_synced_at IS NOT NULL") == "1"
            ),
            "real tracker link and initial poll",
        )
        polls = self.execute("cat", "/tmp/pulls").stdout.count(b"pull")
        assert polls > 0
        assert self.cli("sync")["trackers"][0]["last_successful_sync_at"]
        assert self.execute("cat", "/tmp/pulls").stdout.count(b"pull") == polls
        trigger = (
            "sync",
            "trigger",
            "--profile-id",
            EXTRA,
            "--plugin-id",
            "library_anilist",
            "--direction",
            "pull",
        )
        self.cli(*trigger, auth="guest", success=False)
        self.cli(*trigger, auth="wrong", success=False)
        assert self.execute("cat", "/tmp/pulls").stdout.count(b"pull") == polls
        assert self.cli(*trigger)["synced_at"]
        assert self.execute("cat", "/tmp/pulls").stdout.count(b"pull") > polls
        checkpoint("read-only sync status, owner-only TLS sync trigger and observed provider pull")

    def check_notes(self):
        assert self.sql(f"SELECT length(notes) FROM library_entries WHERE profile_id='{MAIN}'") == "160000"
        assert self.sql(
            f"SELECT count(DISTINCT notes) FROM library_entries WHERE profile_id='{EXTRA}'"
        ) == str(BULK_NOTES)

    def export_archives(self):
        # Independent high-entropy notes keep the compressed archive well over
        # the default gateway request limit. Keep the single-profile case small.
        self.sql(f"""
            WITH titles AS (
                INSERT INTO canonical_media(canonical_id,domain,primary_title)
                SELECT gen_random_uuid(),'movie','Archive film ' || n
                FROM generate_series(1,{BULK_NOTES}) AS n RETURNING canonical_id
            )
            INSERT INTO library_entries(profile_id,canonical_media_id,status,notes)
            SELECT '{EXTRA}',canonical_id,'plan_to_watch',
                string_agg(replace(gen_random_uuid()::text,'-',''),'')
            FROM titles CROSS JOIN generate_series(1,320)
            GROUP BY canonical_id;
        """)
        self.check_notes()
        report = self.cli("export", "--output", FULL)
        assert report["scope"] == "user" and report["includes_secrets"] is False
        assert self.execute("stat", "-c", "%a", FULL).stdout.strip() == b"600"
        size = int(self.execute("stat", "-c", "%s", FULL).stdout)
        assert size > 2 * 1024 * 1024
        assert len(report["streams"]) == 7
        counts = {row["record_type"]: row["record_count"] for row in report["streams"]}
        assert counts["library_entries"] == BULK_NOTES + 1
        checkpoint(
            f"multi-chunk user export over authenticated TLS through client-web "
            f"({size} compressed bytes, {BULK_NOTES + 1} notes)"
        )
        assert self.cli("verify-export", FULL) == report
        single = self.cli("export", "--output", SINGLE, "--profile-id", MAIN)
        assert single["scope"] == "profile" and self.cli("verify-export", SINGLE) == single
        checkpoint("verify-export checksums and record counts for user and single-profile archives")
        return sum(row["record_count"] for row in report["streams"])

    def failure_cases(self):
        output = "/tmp/rejected.tar.zst"
        export = ("export", "--output", output)
        for options in ({"trust": False}, {"auth": "wrong"}, {"auth": ""}, {"url": "http://edge:8443"}):
            self.cli(*export, **options, success=False)
        self.cli(*export, "--profile-id", FOREIGN, success=False)
        self.execute("touch", "/tmp/truncate")
        self.cli(*export, success=False)
        self.execute("unlink", "/tmp/truncate")
        self.execute("test", "!", "-e", output)
        self.cli("export", "--output", FULL, success=False)
        self.execute("cp", FULL, output)
        self.execute("truncate", "-s", "-1", output)
        self.cli("verify-export", output, success=False)
        self.cli("import", "--input", output, success=False)
        self.cli("import", "--input", FULL, "--profile-id", MAIN, success=False)
        self.execute("test", "!", "-e", "/tmp/imported")
        for options in ({"trust": False}, {"auth": "wrong"}, {"auth": "guest"}):
            self.cli("import", "--input", FULL, **options, success=False)
        self.cli("import", "--input", SINGLE, "--profile-id", FOREIGN, success=False)
        self.execute("test", "-f", "/tmp/imported")
        checkpoint(
            "invalid TLS trust, bad credentials, corrupt archives, truncated streams, foreign profiles and overwrite refused"
        )

    def expired_session(self):
        # Leave missing rows that an accepted archive would visibly restore.
        missing = f"FROM library_entries WHERE profile_id='{EXTRA}'"
        self.sql(f"DELETE {missing}")
        self.execute("touch", "/tmp/hold-import")
        with ThreadPoolExecutor(max_workers=1) as pool:
            upload = pool.submit(self.cli, "import", "--input", FULL, success=False)
            try:
                wait_for(
                    lambda: (
                        upload.done()
                        or self.execute("test", "-e", "/tmp/import-held", check=False).returncode == 0
                    ),
                    "a chunked import through client-web",
                )
                assert not upload.done()
                self.sql(
                    f"UPDATE user_sessions SET expires_at=now()-interval '1 second' WHERE user_id='{OWNER}'"
                )
            finally:
                self.execute("unlink", "/tmp/hold-import")
            assert b"unauthenticated" in upload.result()
        assert self.sql(f"SELECT count(*) {missing}") == "0"
        rejected = "/tmp/expired.tar.zst"
        assert b"unauthenticated" in self.cli("export", "--output", rejected, success=False)
        self.execute("test", "!", "-e", rejected)
        checkpoint("session expiry during upload through client-web blocked restore and subsequent export")

    def restore(self, total):
        credentials(self, OWNER, "owner", "family")
        receipt = self.cli("import", "--input", FULL, "--dry-run")
        assert receipt["dry_run"] and receipt["inserted_records"] == total
        assert (
            self.sql("SELECT count(*) FROM profiles")
            == self.sql("SELECT count(*) FROM canonical_media")
            == "0"
        )
        checkpoint("dry-run returned projected counts and left the fresh database empty")
        actual = self.cli("import", "--input", FULL)
        assert actual == {**receipt, "dry_run": False}
        assert self.sql("SELECT count(*) FROM profiles") == "2"
        assert self.sql("SELECT count(*) FROM profile_tracker_links") == "0"
        self.check_notes()
        self.cli("export", "--output", "/tmp/restored.tar.zst")
        self.execute("cmp", FULL, "/tmp/restored.tar.zst")
        checkpoint("actual restore into fresh PostgreSQL and byte-identical re-export")
        self.run("restart", self.name("core"))
        self.ready("core:8080/readyz")
        self.run("restart", self.name("web"))
        self.ready("web:8080/healthz")
        again = self.cli("import", "--input", FULL)
        assert (
            again["inserted_records"] == again["updated_records"] == 0 and again["skipped_records"] == total
        )
        self.check_notes()
        checkpoint(
            "idempotent replay after Core restart skipped every restored record through restarted client-web"
        )

        credentials(self, GUEST, "guest", "member")
        self.sql(
            f"INSERT INTO profiles(profile_id,user_id,name,is_default) VALUES ('{FOREIGN}','{GUEST}','Guest',true)"
        )
        target = ("import", "--input", SINGLE, "--profile-id", FOREIGN)
        self.cli(*target, auth="guest", success=False)
        assert (
            self.cli(*target, "--merge-policy", "keep-existing", "--dry-run", auth="guest")["updated_records"]
            == 0
        )
        apply = (*target, "--merge-policy", "prefer-archive")
        preview = self.cli(*apply, "--dry-run", auth="guest")
        assert preview["updated_records"] > 0
        assert self.cli(*apply, auth="guest") == {**preview, "dry_run": False}
        assert self.sql(f"SELECT count(*) FROM profiles WHERE user_id='{GUEST}'") == "1"
        assert self.sql(f"SELECT is_default FROM profiles WHERE profile_id='{FOREIGN}'") == "t"
        assert self.sql(f"SELECT length(notes) FROM library_entries WHERE profile_id='{FOREIGN}'") == "160000"
        checkpoint("single-profile recovery into an owned default profile with a one-profile limit")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run the wire checks without Python optimization")
    with Checks(sys.argv[1]) as stack:
        stack.start()
        stack.validate_config()
        seed(stack)
        stack.operations()
        count = stack.export_archives()
        stack.failure_cases()
        stack.expired_session()
        stack.wipe()
        checkpoint("wiped the disposable PostgreSQL volume and confirmed the replacement is empty")
        stack.restore(count)
