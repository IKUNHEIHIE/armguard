#!/bin/bash
# Provision isolated engines without opening host ports. Never adopt other containers.
set -euo pipefail
test "$(id -u)" = 0
umask 077
selected=${1:-both}
[[ $selected == both || $selected == mysql || $selected == postgres ]] || exit 2
secrets=/etc/armguard-v1/engines
install -d -m 0700 "$secrets"
if ! docker network inspect ag-db-private >/dev/null 2>&1; then
    docker network create --internal --label org.armguard.owner=engines ag-db-private
fi
test "$(docker network inspect -f '{{.Internal}} {{index .Labels "org.armguard.owner"}}' ag-db-private)" = "true engines"
provision() {
    local engine=$1 image=$2 dest=$3 limit=$4
    shift 4
    local name=ag-engine-$engine volume=ag-data-$engine key=$secrets/$engine
    if docker container inspect "$name" >/dev/null 2>&1; then
        test "$(docker inspect -f '{{index .Config.Labels "org.armguard.owner"}}' "$name")" = "engine-$engine"
        test -s "$key"
        docker start "$name"
        return
    fi
    if docker volume inspect "$volume" >/dev/null 2>&1; then
        test "$(docker volume inspect -f '{{index .Labels "org.armguard.owner"}}' "$volume")" = "engine-$engine"
        test -s "$key"
    else
        docker volume create --label org.armguard.owner="engine-$engine" "$volume"
    fi
    if ! test -s "$key"; then openssl rand -hex 32 > "$key"; fi
    # Only the engine's account and root may read the mounted password.
    docker image inspect "$image" >/dev/null 2>&1 || docker pull "$image"
    local uid
    uid=$(docker run --rm --network none --entrypoint id "$image" -u "$engine")
    chown "$uid" "$key"
    chmod 0400 "$key"
    local opts=()
    if [ "$engine" = mysql ]; then
        printf '[client]\nuser=root\npassword=%s\n' "$(cat "$key")" > "$secrets/mysql.cnf"
        opts=(-e MYSQL_ROOT_HOST=localhost -e MYSQL_ROOT_PASSWORD_FILE=/run/secrets/db-key
              -v "$secrets/mysql.cnf:/run/secrets/client.cnf:ro")
    else
        opts=(-e POSTGRES_PASSWORD_FILE=/run/secrets/db-key)
    fi
    docker run -d --name "$name" --label org.armguard.owner="engine-$engine" \
        --network ag-db-private --restart unless-stopped --cpus 0.75 --memory "$limit" --pids-limit 192 \
        --log-opt max-size=5m --log-opt max-file=2 \
        -v "$volume:$dest" -v "$key:/run/secrets/db-key:ro" \
        "${opts[@]}" "$image" "$@"
}
if [[ $selected != postgres ]];then provision mysql mysql:8.4 /var/lib/mysql 512m --performance-schema=OFF --innodb-buffer-pool-size=64M --max-connections=25 --skip-log-bin; fi
if [[ $selected != mysql ]];then provision postgres postgres:17-alpine /var/lib/postgresql/data 256m -c shared_buffers=32MB -c max_connections=25;fi
for attempt in {1..120}; do
    if { [[ $selected == postgres ]] || docker exec ag-engine-mysql mysql --defaults-extra-file=/run/secrets/client.cnf -Nse 'SELECT 1' >/dev/null 2>&1; } &&
       { [[ $selected == mysql ]] || docker exec -u postgres ag-engine-postgres psql -XAtc 'SELECT 1' >/dev/null 2>&1; }; then
        echo "$selected ready"
        exit 0
    fi
    sleep 1
done
echo 'Database startup timed out' >&2
exit 1
