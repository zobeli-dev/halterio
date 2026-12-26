# The Halterio web app: build the Vite app, then run the Bun server (server/README.md).
# Build context: apps/web. Railway: one replica, healthcheck /healthz.
# Bun is pinned by digest (SC-9); to update, take the digest of the new tag:
#   docker buildx imagetools inspect oven/bun:<version>-alpine

FROM oven/bun:1.5.0-alpine@sha256:7e147893b5d516a55e86dddb9e2613c9ff255533f43d88ae870f5fc86e897645 AS build
WORKDIR /app
COPY package.json bun.lock ./
RUN bun install --frozen-lockfile
COPY . .
RUN bun run build

FROM oven/bun:1.5.0-alpine@sha256:7e147893b5d516a55e86dddb9e2613c9ff255533f43d88ae870f5fc86e897645
WORKDIR /app
COPY --from=build /app/dist ./dist
COPY server ./server
COPY package.json ./
ENV NODE_ENV=production
EXPOSE 3000
USER bun
CMD ["bun", "run", "server/main.ts"]
