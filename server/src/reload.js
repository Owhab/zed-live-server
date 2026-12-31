<script>
(() => {
  const url = (location.protocol === "https:" ? "wss://" : "ws://") + location.host + "/__live_reload";
  const refreshStyles = () => {
    for (const link of document.querySelectorAll('link[rel~="stylesheet"][href]')) {
      const next = new URL(link.href);
      if (next.host !== location.host) continue;
      next.searchParams.set("_reload", Date.now());
      link.href = next.href;
    }
  };
  const connect = () => {
    const socket = new WebSocket(url);
    socket.onmessage = (event) => (event.data === "css" ? refreshStyles() : location.reload());
    socket.onclose = () => setTimeout(connect, 1000);
  };
  connect();
})();
</script>
