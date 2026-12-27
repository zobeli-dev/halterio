# Pinned by digest, as in apps/web/Dockerfile.
FROM oven/bun:1.5.0-alpine@sha256:7e147893b5d516a55e86dddb9e2613c9ff255533f43d88ae870f5fc86e897645
WORKDIR /app
COPY server.ts account.ts delete-account.ts checksums.ts package.json ./
COPY public ./public
ENV NODE_ENV=production
EXPOSE 3000
USER bun
CMD ["bun", "run", "server.ts"]
