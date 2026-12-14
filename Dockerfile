FROM python:3-slim-bookworm

WORKDIR /opt/somfy

COPY requirements.txt ./

RUN apt-get update && apt-get install -y --no-install-recommends \
        build-essential \
        git \
        procps \
    && git clone --depth 1 https://github.com/joan2937/pigpio.git /tmp/pigpio \
    && make -C /tmp/pigpio \
    && make -C /tmp/pigpio install \
    && git clone --depth 1 https://github.com/joan2937/lg.git /tmp/lg \
    && make -C /tmp/lg \
    && make -C /tmp/lg install \
    && python -m pip install --no-cache-dir /tmp/lg/PY_LGPIO \
    && python -m pip install --no-cache-dir -r requirements.txt \
    && ldconfig \
    && rm -rf /tmp/pigpio /tmp/lg \
    && apt-get purge -y --auto-remove build-essential git \
    && rm -rf /var/lib/apt/lists/*

RUN mkdir -p /opt/somfy/log /opt/somfy/config

COPY ./*.py /opt/somfy/
COPY ./html /opt/somfy/html/
COPY ./defaultConfig.conf /opt/somfy/config/operateShutters.conf
COPY entrypoint.sh /opt/somfy/

VOLUME ["/opt/somfy/config", "/opt/somfy/log"]
EXPOSE 80 443

ENTRYPOINT ["sh", "/opt/somfy/entrypoint.sh"]
