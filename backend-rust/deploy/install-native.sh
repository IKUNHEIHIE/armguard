# Sourced by initialize.sh while holding the installation lock.
# Existing data and unmanaged packages must never be adopted implicitly.
native_setup() {
    local state=/etc/armguard-native unit port datadir binary version
    local -a deps
    if [[ $kind == mariadb ]]; then
        unit=mariadb.service; port=3306; datadir=/var/lib/mysql; binary=/usr/sbin/mariadbd
        deps=(mariadb-server mariadb-client)
    else
        port=5432; datadir=/var/lib/postgresql; binary=/usr/bin/pg_lsclusters
        deps=(postgresql postgresql-client)
    fi
    install -d -m0755 "$state"
    phase=existing
    if [[ ! -f $state/$kind && ! -f $state/$kind.pending ]]; then
        if [[ $kind == mariadb ]]; then
            [[ ! -x /usr/sbin/mysqld && ! -x $binary ]]
        elif [[ -x $binary ]]; then
            [[ -z $(pg_lsclusters --no-header) ]]
        fi
        [[ ! -e $datadir && ! -L $datadir ]]
        phase=native_port
        local listeners
        listeners=$(ss -H -ltn "sport = :$port")
        [[ -z $listeners ]]
        packages "${deps[@]}"
        touch "$state/$kind.pending"
    fi
    phase=native_files
    [[ -x $binary && -d $datadir ]]
    phase=native_ops
    bash install-ops.sh /opt/armguard-v1/armguard-ops native
    install -d -m0700 -o ag-ops -g ag-ops /var/lib/armguard-ops
    runuser -u ag-ops -- touch "/var/lib/armguard-ops/$kind.lock"
    if [[ $kind == mariadb ]]; then
        phase=native
        if [[ ! -f $state/$kind ]]; then
            cat > /etc/mysql/mariadb.conf.d/90-armguard.cnf <<'CNF'
[mariadbd]
bind-address=127.0.0.1
innodb_buffer_pool_size=64M
max_connections=30
CNF
        fi
        phase=native_start
        systemctl enable "$unit"
        systemctl restart "$unit"
        phase=native_access
        mariadb --no-defaults --protocol=socket --socket=/run/mysqld/mysqld.sock <<'SQL'
CREATE USER IF NOT EXISTS 'ag-ops'@'localhost' IDENTIFIED VIA unix_socket;
GRANT CREATE USER ON *.* TO 'ag-ops'@'localhost';
GRANT SELECT (User,Host) ON mysql.user TO 'ag-ops'@'localhost';
GRANT SELECT ON mysql.proc TO 'ag-ops'@'localhost';
CREATE DATABASE IF NOT EXISTS armguard_meta;
CREATE TABLE IF NOT EXISTS armguard_meta.accounts (login VARCHAR(32) PRIMARY KEY,dbname VARCHAR(64) NOT NULL);
GRANT SELECT,INSERT,DELETE ON armguard_meta.accounts TO 'ag-ops'@'localhost';
GRANT ALL PRIVILEGES ON `ag\_%`.* TO 'ag-ops'@'localhost' WITH GRANT OPTION;
SQL
        runuser -u ag-ops -- mariadb --no-defaults --protocol=socket --socket=/run/mysqld/mysqld.sock -Nse 'SELECT 1'
    else
        # Debian's postgresql.service is a meta unit. Manage just the default cluster.
        phase=native_cluster
        version=$(pg_lsclusters --no-header | awk '$2=="main" && $3==5432 && $5=="postgres"{print $1}')
        [[ $version =~ ^[0-9]+$ && $version -ge 16 ]]
        unit="postgresql@$version-main.service"
        if [[ -f $state/$kind ]];then
            [[ $(cat "$state/$kind") == "$unit" ]]
        else
            phase=native
            pg_conftool "$version" main set listen_addresses localhost
            pg_conftool "$version" main set shared_buffers 32MB
            pg_conftool "$version" main set max_connections 30
        fi
        phase=native_start
        systemctl enable postgresql.service
        systemctl restart "$unit"
        phase=native_access
        runuser -u postgres -- psql -X -p 5432 -d postgres -v ON_ERROR_STOP=1 <<'SQL'
SELECT 'CREATE ROLE "ag-ops" LOGIN CREATEDB CREATEROLE' WHERE NOT EXISTS (SELECT FROM pg_roles WHERE rolname='ag-ops') \gexec
SQL
        runuser -u ag-ops -- psql -X -p 5432 -d postgres -Atc 'SELECT 1'
    fi
    phase=native
    printf '%s\n' "$unit" > "$state/$kind.next"
    mv -f "$state/$kind.next" "$state/$kind"
    rm -f "$state/$kind.pending"
    configure_ops_vault
}
native_setup
