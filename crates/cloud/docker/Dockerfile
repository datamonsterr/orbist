FROM python:3.13-alpine
WORKDIR /app
COPY server.py .
VOLUME /data
EXPOSE 8787
CMD ["python", "-B", "server.py"]
