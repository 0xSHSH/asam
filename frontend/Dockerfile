FROM node:22-alpine AS build
WORKDIR /app
COPY package.json package-lock.json ./
RUN npm ci
COPY . .
# The /api proxy destination is fixed at build time.
ARG BACKEND_URL=http://127.0.0.1:8080
ENV BACKEND_URL=$BACKEND_URL
RUN npm run build

FROM node:22-alpine
WORKDIR /app
ENV NODE_ENV=production
COPY --from=build /app ./
RUN addgroup -S asam && adduser -S asam -G asam && chown -R asam:asam /app/.next
USER asam
EXPOSE 3000
CMD ["npx", "next", "start", "-p", "3000"]
