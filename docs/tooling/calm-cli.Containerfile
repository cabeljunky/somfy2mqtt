# FINOS CALM CLI with Chromium, for `calm validate` and `calm docify --export-diagrams`. calm-cli.sh builds it; it is not published.
ARG NODE_IMAGE=public.ecr.aws/docker/library/node:26-alpine@sha256:5f34ae846dc28d3666d2929d94301a3cf79ca946c36f467525ee869dfb171e33
FROM ${NODE_IMAGE}

ARG CALM_CLI_VERSION=1.76.0
RUN apk add --no-cache chromium font-noto \
  && npm install --global --no-fund --no-audit --no-update-notifier "@finos/calm-cli@${CALM_CLI_VERSION}" \
  && npm cache clean --force

ENV HOME=/tmp npm_config_update_notifier=false CALM_BROWSER=/usr/bin/chromium-browser
USER node
ENTRYPOINT ["calm"]
