# 部署服务端

国内三节点集群使用已有的 Nginx Proxy Manager 和 APISIX，见[国内多机发布](#国内多机发布)。

以下单机部署流程把 `server/` 发布到一台已经有别的站点的 Linux 服务器上。

```
用户 ──443──▶ 宿主机 Nginx（证书、域名跳转）──▶ 127.0.0.1:9480 APISIX ──▶ server-1（主）
                                                                    └─▶ server-2（备）
```

- **宿主机 Nginx** 管 80/443 和证书。Duolo 只新增 `/etc/nginx/conf.d/duolo.conf`，每次改之前先备份，`nginx -t` 不通过就换回去。
- **APISIX**（standalone 模式，不用 etcd）只监听本机端口，按域名路由，对上游做健康检查。
- **两个服务端实例，主备**。平时只用主，主重启或不健康时 APISIX 自动切到备，发布时轮流重启，不断线。
  切换期间同一个账号的设备可能分别连在两台上，消息、在线状态、解除设备都通过 PostgreSQL 的 `LISTEN/NOTIFY`
  转到对方连着的那台（见 server/src/relay.ts）；本机网页隧道的 `transient` 消息经 `relay_transient` 表转过去，取走就删。
  还没做成多台同时分流：限流的计数、演示用的配对和会话都只在一台实例里，分流后会出错。
- 所有文件在服务器的 `/opt/duolo`：`releases/<版本>` 是每次发布的源码（留最近 3 个），`current` 指向正在用的版本，
  `shared/` 放环境变量、证书和 APISIX 的路由。

## 本机的配置（不进仓库）

服务器地址、密钥只放在本机的两个文件里，都在 `.gitignore` 里：

| 文件 | 内容 |
| --- | --- |
| `deploy/.env.deploy` | SSH 地址、域名、证书邮箱、APISIX 端口。模板：`.env.deploy.example` |
| `deploy/.env.production` | 服务端的环境变量（数据库、登录密钥、豆包等），上传到服务器。模板：`.env.production.example` |

## 第一次部署

服务器要有 Docker（带 compose 插件）和 Nginx，并且 `nginx.conf` 引入了 `conf.d/*.conf`。登录用户是 root，
或者能免密码 `sudo`。

```sh
deploy/deploy.sh init       # 生成两个配置文件，再填 DUOLO_SSH 等
deploy/deploy.sh check      # 检查 SSH、Docker、Nginx、端口和域名解析
deploy/deploy.sh db-init    # 可选：用 DUOLO_DB_ADMIN_URL 在托管 PostgreSQL 上建 duolo 库，写进 .env.production
```

在域名服务商的控制台加解析，都指向服务器的公网地址：

| 域名 | 记录 |
| --- | --- |
| `${DUOLO_DOMAIN}`、`www.${DUOLO_DOMAIN}` | A → 服务器地址 |
| `duolo.cc`、`www.duolo.cc` | A → 服务器地址（会 301 跳到 `https://${DUOLO_DOMAIN}`） |

域名在 Cloudflare 时，第一次申请证书前先用「仅 DNS」（灰色云朵）；证书申请好以后可以开代理（橙色云朵），
SSL 模式选「完全（严格）」，并在 `.env.deploy` 里设 `DUOLO_CLOUDFLARE=1`。

```sh
deploy/deploy.sh setup      # 上传环境变量、配置 Nginx 站点、申请证书、装续期任务
deploy/deploy.sh release    # 发布
```

`setup` 可以重复运行：某个域名的解析还没生效、证书没申请到时，等生效了再运行一次就行。证书每天检查两次续期
（`/etc/cron.d/duolo-certificate`），换了证书才 reload Nginx。

## 日常发布

```sh
deploy/deploy.sh release    # 发布当前提交（HEAD），没提交的改动不会发布
deploy/deploy.sh status     # 容器状态和经过网关的 /health
deploy/deploy.sh logs server-1
```

`release` 的步骤（`remote/release.sh`）：构建镜像 → 生成 APISIX 路由 → 先换备、再换主 → 重启一次备，让切过去的
连接回到主 → 经过 APISIX 检查 `/health` → 切换 `current`。任何一步失败都换回上一个版本。

改了 `.env.production` 之后运行 `setup` 上传，再 `release` 一次让服务端用上新的环境变量。

服务器上由 systemd 读这个文件，值里的反斜杠和引号会被它处理（旧版 systemd 连单引号里的也处理），APNs 密钥的 `\n`、
Firebase 服务账号 JSON 里的引号原样写进去就会被改坏。`setup` 上传前先运行 `deploy/check-env.py`：这类值没写对时停下，
`deploy/check-env.py deploy/.env.production --fix` 把它们改写成双引号里转义好的形式；没配推送（`APNS_*`、
`FCM_SERVICE_ACCOUNT_JSON`）只给出警告。多机部署时直接改各节点的 `/opt/duolo/shared/.env.production`，改前也用它检查一遍。
服务端启动时会在日志里写明 APNs、FCM 各自开没开（`[push] APNs: on`）。

## 国内多机发布

`${DUOLO_DOMAIN}` 由入口机上的 Nginx Proxy Manager 终止 TLS，经 Docker 内网把 HTTP 和 WebSocket 转到现有 APISIX 的 `9080`。此部署使用 NPM 的自定义 Nginx 配置，证书由容器内的 Certbot 管理。入口机上可用 `systemctl list-timers duolo-cn-certificate.timer` 查看续期时间。

`duo.ottermind.cn`（ICP 备案的域名）是 `duolo.ottermind.cn` 的别名：两者共用名为 `duolo.ottermind.cn` 的证书，NPM 的 `/data/nginx/custom/duolo/site.conf` 同时接这两个域名，转给 APISIX 时把 `Host` 固定写成 `duolo.ottermind.cn`，因为 APISIX 的路由只认 `DUOLO_DOMAIN`。以后把 `DUOLO_DOMAIN` 换成 `duo.ottermind.cn` 时，这一行要一起改。

每台 x86-64 Linux 后端运行 `duolo-server.service`，Node 与服务端一起发布。服务从权限为 600 的 `/opt/duolo/shared/.env.production` 读取共享的 PostgreSQL 连接串、登录签名密钥和 `PUBLIC_URL`，从同目录的 `node.env` 读取本机内网 `HOST`。首次部署先启动一台，应用启动时自动执行数据库迁移，然后逐台启动其余节点。国内集群使用同一个独立的 `duolo` 库。

后续发布在有 Docker 和 Python 3 的本机执行。本机的 `deploy/.env.fleet` 保存入口域名（`DUOLO_DOMAIN`）、SSH 地址、SSH 密钥路径（导出 `DUOLO_SSH_KEY`）、后端内网 IP、网关上 APISIX 的配置文件路径和 Nginx 到 APISIX 的 Docker 子网，已在 Git 忽略规则中。各节点安装的激活脚本为 `/opt/duolo/activate-node.sh`，入口机在 `/opt/duolo/gateway/deploy/` 保存本仓库的路由模板和 `remote/fleet-route.py`，后者使用系统的 PyYAML。

```sh
. deploy/.env.fleet
deploy/fleet-stage.sh "$PRIMARY_SSH" "$SECONDARY_SSH" "$GATEWAY_SSH"
python3 deploy/fleet-release.py --gateway "$GATEWAY_SSH" --identity "$DUOLO_SSH_KEY" \
  --domain "$DUOLO_DOMAIN" --proxy-network "$PROXY_NETWORK" --apisix-config "$APISIX_CONFIG" \
  "$(git rev-parse --short HEAD)" "$PRIMARY_SSH=$PRIMARY_IP" "$SECONDARY_SSH=$SECONDARY_IP" "$GATEWAY_SSH=$GATEWAY_IP"
curl --fail "https://$DUOLO_DOMAIN/health"
```

参数按主节点到备用节点排列。发布程序持有网关发布锁，按相反顺序逐台将节点移出上游、激活新版本、验证健康、恢复路由。激活失败时尝试切回该机上一版本，发布中止，其余健康节点继续服务。被重启节点上的长连接需要重连。旧版本保存在 `/opt/duolo/releases/`，应用回退不会回退数据库迁移。
