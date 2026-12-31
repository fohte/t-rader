# syntax=docker/dockerfile:1

# Keep the Node.js version in sync with .mise.toml.
FROM node:24.24.0-slim AS base
WORKDIR /app
ENV PNPM_HOME=/pnpm
ENV PATH=$PNPM_HOME:$PATH
# Node.js 25+ no longer bundles Corepack: https://github.com/nodejs/corepack
RUN npm install -g corepack@0.35.0 && npm cache clean --force && corepack enable

# workspace member を追加したら、deps と prod-deps の両方に
# COPY <pkg>/package.json <pkg>/ を追記すること (frontend/Dockerfile の builder stage も同様)。
FROM base AS deps
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml ./
COPY frontend/package.json frontend/
COPY agent/package.json agent/
COPY patches/ patches/
RUN --mount=type=cache,id=pnpm-store,target=/pnpm/store \
    pnpm install --frozen-lockfile

# ローカル開発用ステージ (docker compose up agent で使用)
# package.json (packageManager フィールド) が無いと corepack が pin されたバージョンを
# 解決できず、最新版のダウンロードを試みてネットワーク不通時に起動が失敗する。
FROM base AS dev
COPY --from=deps /app/package.json ./package.json
COPY --from=deps /app/node_modules ./node_modules
COPY --from=deps /app/agent/node_modules ./agent/node_modules
WORKDIR /app/agent
CMD ["pnpm", "dev"]

FROM deps AS builder
COPY . .
RUN pnpm --filter agent build

# deps の full workspace install を runtime dependency tree に含めないよう、独立 stage で deploy する。
FROM base AS prod-deps
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml ./
COPY frontend/package.json frontend/
COPY agent/package.json agent/
COPY patches/ patches/
# 同じ依存でも pnpm の管理ファイルは install ごとに変わるため、COPY layer の入力から除く。
RUN --mount=type=cache,id=pnpm-store,target=/pnpm/store \
    pnpm --filter agent --prod deploy /deploy && \
    rm -f /deploy/node_modules/.modules.yaml \
      /deploy/node_modules/.pnpm-workspace-state-v1.json \
      /deploy/node_modules/.pnpm/*/.pnpm-shared-files

# runAsUser/runAsGroup 1000 (node user) は infra 側 Deployment の securityContext で
# 強制される。kubelet は非数値の USER に対して runAsNonRoot を検証できないため、
# このイメージの node ユーザーの uid/gid 1000 を崩さないこと。
FROM base AS runtime
ENV NODE_ENV=production
COPY agent/package.json ./agent/package.json
COPY --from=prod-deps /deploy/node_modules ./agent/node_modules
COPY --from=builder /app/agent/dist ./agent/dist
COPY agent/drizzle ./agent/drizzle
USER node
WORKDIR /app/agent
EXPOSE 8080
CMD ["node", "--import", "@fohte/service-kit/otel-register", "dist/index.js"]

LABEL org.opencontainers.image.source=https://github.com/fohte/t-rader
