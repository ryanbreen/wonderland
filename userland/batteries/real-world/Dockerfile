# The two images run.py builds: `proxy`, which records and replays the servers, and `test`,
# where the scripts run. Each names its base by digest.
FROM mitmproxy/mitmproxy@sha256:1287b9c8624fb66542863408db36775f990404ad3963df85557ad430057e7687 AS proxy
# Starting mitmdump writes its throwaway certificate authority. It stays in these images.
RUN timeout 10 docker-entrypoint.sh mitmdump -q -n; test -s /home/mitmproxy/.mitmproxy/mitmproxy-ca-cert.pem
COPY proxy.py /proxy.py
CMD ["mitmdump", "-q", "-s", "/proxy.py", "--set", "connection_strategy=lazy", \
     "--set", "keep_host_header=true", "--set", "upstream_cert=false", \
     "--set", "server_replay_ignore_content=true", "--set", "server_replay_refresh=false", \
     "--mode", "reverse:http://unset.invalid:80@80", \
     "--mode", "reverse:https://unset.invalid:443@443", "--mode", "dns@53"]

# Debian stable by the digest tools/bcapture/linux.Dockerfile uses, with its packages of the
# reference programs. run.py writes the versions of curl and wget in results.tsv.
FROM debian:stable-slim@sha256:a64d9dbf633e2a2503afac76be521dc25d9b5765150b30d31a3914d4ae969cab AS test
RUN apt-get update && apt-get install -y --no-install-recommends \
    bash ca-certificates curl wget jq coreutils grep sed gawk diffutils findutils bc dc procps psmisc \
    bsdextrautils util-linux gzip bzip2 xz-utils zstd tar cpio unzip zip file less ed patch time \
    openssl uuid-runtime dos2unix python3-minimal bind9-host bind9-dnsutils hostname gettext-base \
    && rm -rf /var/lib/apt/lists/*
# From the image that was just built: a cached stage can hold another authority.
COPY --from=real-world-proxy /home/mitmproxy/.mitmproxy/mitmproxy-ca-cert.pem /usr/local/share/ca-certificates/replay.crt
RUN update-ca-certificates && useradd -m -u 1000 user
COPY programs /usr/local/lib/real-world/programs/
COPY timed /usr/local/lib/real-world/
COPY guest.sh at.sh /usr/local/lib/real-world/
