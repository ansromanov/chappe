#!/usr/bin/env bash
# Starts a throwaway PostgreSQL with TLS on, for the TLS handshake test of chappe-bus. CI runs
# it through .github/actions/postgres-tls. Needs docker and openssl.
#
#   eval "$(scripts/postgres-tls-test.sh)"
#   cargo test -p chappe-bus a_tls_server_is_reached
#   docker stop chappe-pg-tls
#
# The certificate authority and the server's certificate (for `localhost`) are made here, in
# a temporary directory, and are good for one day. Trust authentication: no password.
set -euo pipefail

name=chappe-pg-tls
port="${CHAPPE_TLS_PORT:-55433}"
dir="$(mktemp -d)"

openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj "/CN=chappe test CA" \
    -keyout "$dir/ca.key" -out "$dir/ca.crt" 2>/dev/null
openssl req -newkey rsa:2048 -nodes -subj "/CN=localhost" \
    -keyout "$dir/server.key" -out "$dir/server.csr" 2>/dev/null
printf 'subjectAltName=DNS:localhost\n' >"$dir/ext.cnf"
openssl x509 -req -in "$dir/server.csr" -CA "$dir/ca.crt" -CAkey "$dir/ca.key" \
    -CAcreateserial -days 1 -extfile "$dir/ext.cnf" -out "$dir/server.crt" 2>/dev/null
chmod 644 "$dir"/server.*

# The server refuses a key that others can read, so it is copied in and locked down there.
docker run -d --rm --name "$name" -p "127.0.0.1:$port:5432" \
    -e POSTGRES_HOST_AUTH_METHOD=trust -v "$dir:/certs:ro" postgres:16 \
    bash -c 'install -o postgres -m 600 /certs/server.key /var/lib/postgresql/server.key &&
             install -o postgres -m 644 /certs/server.crt /var/lib/postgresql/server.crt &&
             exec docker-entrypoint.sh postgres -c ssl=on \
                 -c ssl_cert_file=/var/lib/postgresql/server.crt \
                 -c ssl_key_file=/var/lib/postgresql/server.key' >/dev/null

for _ in $(seq 1 60); do
    if docker exec "$name" pg_isready -U postgres -h 127.0.0.1 >/dev/null 2>&1; then
        break
    fi
    sleep 1
done
docker exec "$name" pg_isready -U postgres -h 127.0.0.1 >&2 || {
    docker logs "$name" >&2
    echo "PostgreSQL with TLS did not become ready" >&2
    exit 1
}

echo "export CHAPPE_TEST_POSTGRES_TLS_URL=postgres://postgres@localhost:$port/postgres"
echo "export CHAPPE_TEST_POSTGRES_TLS_ROOT=$dir/ca.crt"
