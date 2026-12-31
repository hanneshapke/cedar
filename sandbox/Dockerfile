# The environment an agent's tools run in. Build with:
#
#     docker build -t cedar-sandbox sandbox/
#
# Keep it small and unprivileged. cedar starts it with dropped capabilities and memory/CPU/pid
# limits (see src/sandbox/), as a Docker container or, when an admin turns it on, an OpenShell
# sandbox, and without network unless SANDBOX_NETWORK or SANDBOX_POLICY says otherwise. Anything
# the agent should be able to run offline has to be installed here; with network access it can
# also `pip install` packages itself (see below).
FROM debian:bookworm-slim

# Debian marks its python as "externally managed", which makes `pip install` refuse to run outside
# a venv. The container is disposable, so that marker is removed and pip works directly.
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates coreutils curl git jq python3 python3-pip python3-venv \
        fonts-dejavu libpango-1.0-0 libpangoft2-1.0-0 libharfbuzz0b libharfbuzz-subset0 libfontconfig1 \
    && rm -rf /var/lib/apt/lists/* \
    && rm -f /usr/lib/python3*/EXTERNALLY-MANAGED

# The renderer behind cedar's `generate_pdf` tool: Markdown or HTML in, PDF out, via WeasyPrint.
# WeasyPrint comes from PyPI rather than apt because Debian's package pulls in scipy and a C++
# toolchain (over 1 GB); the pango and fontconfig libraries above are all it needs from the OS.
# The script is a plain command, so the agent can also call it from `bash`.
RUN pip install --no-cache-dir weasyprint markdown
COPY --chmod=0755 render_pdf.py /usr/local/bin/cedar-render-pdf

# The libraries behind `generate_chart` (matplotlib), `read_document` (pypdf, openpyxl, python-pptx,
# and lxml, which cedar_office below parses XML with), and the page images of attached PDFs
# (pypdfium2, pillow), and python-docx for the scripts the agent writes. They are ordinary packages
# too, so the agent can also use them directly from `run_python`. MPLBACKEND keeps matplotlib off any
# display backend.
RUN pip install --no-cache-dir matplotlib pypdf python-docx openpyxl python-pptx lxml pypdfium2 pillow
COPY --chmod=0755 render_chart.py /usr/local/bin/cedar-render-chart
COPY --chmod=0755 read_document.py /usr/local/bin/cedar-read-document
COPY --chmod=0755 render_pages.py /usr/local/bin/cedar-render-pages

# cedar_office is what `cedar-read-document` opens and reads Word, Excel and PowerPoint files with:
# limits on how many parts and how large a file may be, and no external XML entity. It goes where
# pip puts packages, so `run_python` can import it too.
COPY cedar_office /tmp/cedar_office
RUN dir="$(python3 -c 'import sysconfig; print(sysconfig.get_path("purelib"))')" \
    && mv /tmp/cedar_office "$dir/cedar_office" \
    && chmod -R a+rX "$dir/cedar_office" \
    && python3 -m compileall -q "$dir/cedar_office"

# ffmpeg reads the audio and video files `transcribe_audio` is given, and turns their sound into
# the plain WAV that cedar's speech model takes. It runs here, not on the host, because such a
# file is someone else's bytes. The agent can also use it from `bash`, to cut or convert a file.
RUN apt-get update \
    && apt-get install -y --no-install-recommends ffmpeg \
    && rm -rf /var/lib/apt/lists/*

# uid/gid 1000 must match the `--user` cedar passes to `docker run` (OpenShell runs the image's
# USER). /workspace is created and owned by that user so the conversation's named volume mounted
# there inherits the right ownership. It is not the image's working directory: OpenShell won't
# mount a volume over that, so the working directory is /sandbox (OpenShell's own convention) and
# cedar runs every command in /workspace explicitly, on either runtime.
RUN groupadd --gid 1000 agent \
    && useradd --uid 1000 --gid 1000 --create-home --shell /bin/sh agent \
    && mkdir /workspace /sandbox \
    && chown agent:agent /workspace /sandbox

# The agent can't write to the system site-packages, so pip falls back to a user install. Point
# that at the workspace: the workspace volume outlives the container, so packages installed in
# one turn are still there in the next. Scripts the packages install land on PATH the same way.
ENV PYTHONUSERBASE=/workspace/.local \
    PATH=/workspace/.local/bin:/usr/local/bin:/usr/bin:/bin \
    PIP_DISABLE_PIP_VERSION_CHECK=1 \
    MPLBACKEND=Agg

USER agent
WORKDIR /sandbox
