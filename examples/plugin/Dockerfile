FROM python:3.13-slim
RUN pip install --no-cache-dir "websockets>=14,<16"
COPY plugin.py /plugin.py
USER nobody
CMD ["python", "-u", "/plugin.py"]
