{{/* The name of every object: the release, with -somfy2mqtt unless it already has it */}}
{{- define "somfy2mqtt.fullname" -}}
{{- if contains .Chart.Name .Release.Name -}}
{{- .Release.Name | trunc 63 | trimSuffix "-" -}}
{{- else -}}
{{- printf "%s-%s" .Release.Name .Chart.Name | trunc 63 | trimSuffix "-" -}}
{{- end -}}
{{- end -}}

{{- define "somfy2mqtt.selectorLabels" -}}
app.kubernetes.io/name: {{ .Chart.Name }}
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end -}}

{{- define "somfy2mqtt.labels" -}}
{{ include "somfy2mqtt.selectorLabels" . }}
app.kubernetes.io/version: {{ .Values.image.tag | default .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version | replace "+" "_" }}
{{- end -}}

{{/* registry/repository:tag, or @digest when one is given */}}
{{- define "somfy2mqtt.image" -}}
{{- $registry := .Values.image.registry | trimSuffix "/" -}}
{{- $repository := .Values.image.repository -}}
{{- if $registry }}{{ $repository = printf "%s/%s" $registry $repository }}{{ end -}}
{{- if .Values.image.digest -}}
{{- printf "%s@%s" $repository .Values.image.digest -}}
{{- else -}}
{{- printf "%s:%s" $repository (.Values.image.tag | default .Chart.AppVersion) -}}
{{- end -}}
{{- end -}}

{{- define "somfy2mqtt.hostNetwork" -}}
{{- if .Values.hostNetwork }}true{{ end -}}
{{- end -}}

{{- define "somfy2mqtt.serviceAccountName" -}}
{{- if .Values.serviceAccount.create -}}
{{- .Values.serviceAccount.name | default (include "somfy2mqtt.fullname" .) -}}
{{- else -}}
{{- .Values.serviceAccount.name | default "default" -}}
{{- end -}}
{{- end -}}

{{/* OpenBao: is it on for this remote value (config, otlpHeaders, trustedCA, ingressTLS)? */}}
{{- define "somfy2mqtt.fromOpenbao" -}}
{{- $v := index .root.Values.openbao .name -}}
{{- if and .root.Values.openbao.enabled $v.key }}true{{ end -}}
{{- end -}}

{{/* The Secret that OpenBao fills, with the keys operateShutters.conf, otlp-headers and ca.crt */}}
{{- define "somfy2mqtt.openbaoSecret" -}}
{{- printf "%s-openbao" (include "somfy2mqtt.fullname" .) -}}
{{- end -}}

{{/* The seed of the config: "<secret> <key>", or nothing */}}
{{- define "somfy2mqtt.seed" -}}
{{- $openbao := include "somfy2mqtt.fromOpenbao" (dict "root" . "name" "config") -}}
{{- if and $openbao .Values.config.existingSecret -}}
{{- fail "config.existingSecret and openbao.config.key: give the seed of the config one way" -}}
{{- else if $openbao -}}
{{- printf "%s %s" (include "somfy2mqtt.openbaoSecret" .) "operateShutters.conf" -}}
{{- else if .Values.config.existingSecret -}}
{{- printf "%s %s" .Values.config.existingSecret .Values.config.key -}}
{{- end -}}
{{- end -}}

{{/* The extra CAs: "<secret> <key or empty for all>", or nothing */}}
{{- define "somfy2mqtt.trustedCA" -}}
{{- $openbao := include "somfy2mqtt.fromOpenbao" (dict "root" . "name" "trustedCA") -}}
{{- if and $openbao .Values.trustedCA.existingSecret -}}
{{- fail "trustedCA.existingSecret and openbao.trustedCA.key: give the CA certificates one way" -}}
{{- else if $openbao -}}
{{- printf "%s ca.crt" (include "somfy2mqtt.openbaoSecret" .) -}}
{{- else if .Values.trustedCA.existingSecret -}}
{{- .Values.trustedCA.existingSecret -}}
{{- end -}}
{{- end -}}

{{/* The port of a URL: http://host:4318 -> 4318; without a port 80 or 443 */}}
{{- define "somfy2mqtt.urlPort" -}}
{{- $hostPort := regexReplaceAll "^[a-z]+://([^/]*).*$" . "${1}" -}}
{{- if regexMatch ":[0-9]+$" $hostPort -}}
{{- regexFind "[0-9]+$" $hostPort -}}
{{- else if hasPrefix "https://" . -}}443{{- else -}}80{{- end -}}
{{- end -}}
