# Deployment

A push to `master` publishes what changed. Both workflows can also be started by hand on GitHub's Actions tab.

| Workflow | Command | Goes to |
|---|---|---|
| Deploy website | `just deploy-website` | the FTP root, which is the web root of `zestrel.app` |
| Deploy API and relay | `just deploy-hosted` | `apps/zestrel_server` and `apps/zestrel_relay` in the FTP root |

They use the repository secrets `WEBSITE_FTP_HOST`, `WEBSITE_FTP_USERNAME` and `WEBSITE_FTP_PASSWORD`. The FTP server's
certificate is self-signed, so its fingerprint is written in both workflows. Update it there when the certificate is
renewed.

The programs restart themselves. Each looks every five seconds at the `.sha256` file beside it, which is uploaded last,
and stops when a complete new version has arrived. Supervisor then starts the new one. A version that can't start is
**not** rolled back: publish a fix, or an older commit.

## Setting up the server once

The web root is assumed to be `/www/wwwroot/zestrel.app`. Commands run as root.

### 1. Settings

Settings stay outside the web root, where neither a browser nor the FTP account can reach them.

```sh
install -d -o root -g www -m 750 /etc/zestrel
install -d -o www -g www -m 750 /var/log/zestrel
openssl rand -hex 32   # the relay's access token
nano /etc/zestrel/.env
chown root:www /etc/zestrel/.env && chmod 640 /etc/zestrel/.env
```

```sh
API_PORT=8090
RELAY_PORT=8091
DATABASE_URL=mysql://zestrel:PASSWORD@127.0.0.1:3306/zestrel
LOG_DIR=/var/log/zestrel
RELAY_ACCESS_TOKEN=THE_TOKEN
SMTP_HOST=smtp.example.com
SMTP_USERNAME=USERNAME
SMTP_PASSWORD=PASSWORD
MAIL_FROM="Zestrel <noreply@zestrel.app>"
```

Create the MySQL database and user in aaPanel first. In `DATABASE_URL`, characters like `@`, `/` and `#` in the password
must be percent-encoded. Without the mail settings the API runs, but nobody can create an account or reset a password. [.env.example](../.env.example) lists every setting.

### 2. Supervisor

Add two programs, both with user `www`, one process, and run directory `/etc/zestrel`, because that is where they look for
`.env`:

| Name | Start command |
|---|---|
| `zestrel-api` | `/www/wwwroot/zestrel.app/apps/zestrel_server` |
| `zestrel-relay` | `/www/wwwroot/zestrel.app/apps/zestrel_relay` |

`autorestart` must be `true`. With `unexpected`, new versions never start, because the programs stop without an error.

### 3. Keep `apps/` private

In the nginx configuration of `zestrel.app`, above the other `location` blocks:

```nginx
location ^~ /apps/ { return 404; }
```

nginx ignores `.htaccess`, so without this anyone can download the programs.

### 4. Proxies

Create the sites `api.zestrel.app` and `relay.zestrel.app`, give both a certificate, and add a reverse proxy to each:
`http://127.0.0.1:8090` for the API and `http://127.0.0.1:8091` for the relay. Browsers and apps only accept HTTPS on
`.app` domains.

Both keep WebSockets open, so both need these lines, each with its own port:

```nginx
location / {
    proxy_pass http://127.0.0.1:8091;
    proxy_http_version 1.1;
    proxy_set_header Host $host;
    proxy_set_header X-Real-IP $remote_addr;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection "upgrade";
    proxy_buffering off;
    proxy_read_timeout 1h;
    proxy_send_timeout 1h;
}
```

Keep the `X-Real-IP` line. The API uses that address to decide whether a sign-in needs a code. Without it, every sign-in
needs one.

In Cloudflare, set `relay` and `api` to **DNS only**. Otherwise all relayed video passes through Cloudflare, and the API
sees Cloudflare's addresses instead of the users': strangers then share one limit on sign-in attempts, and the address
stored for each computer is wrong.

### 5. Check

```sh
curl https://api.zestrel.app/health                                              # {"status":"ok",...}
curl 'https://api.zestrel.app/releases?count=1'                                  # {"versions":[...],...}
curl -o /dev/null -w '%{http_code}\n' https://relay.zestrel.app/ping             # 200
curl -o /dev/null -w '%{http_code}\n' https://zestrel.app/apps/zestrel_relay     # 404
```

## Not set up yet

The relay doesn't answer iroh's address lookups over UDP port 7842. They help computers behind different routers find a direct path.
Without them more sessions go through the relay, which works but adds delay and uses the server's bandwidth.
