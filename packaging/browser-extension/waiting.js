// Shared by the popup and the isolated page script. Match the two native lights.
// The caller owns the cancellation function, including during the initial delay.
function ribotranWait(show) {
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  const dots = document.createElement("span");
  dots.className = "ribotran-dots";
  dots.setAttribute("aria-hidden", "true");
  dots.style.cssText = "display:inline-flex;position:relative;flex:none;align-items:center;justify-content:center;width:26px;height:16px;";

  function paint() {
    for (const animation of dots.getAnimations({ subtree: true })) animation.cancel();
    if (reduced.matches) return;
    dots.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 160 });
    [...dots.children].forEach((dot, i) => {
      dot.animate([
        { transform: "translateX(-6px)" },
        { transform: "translateY(-2.33px) scale(1.13)", zIndex: 1 },
        { transform: "translateX(6px)" },
        { transform: "translateY(2.33px) scale(.87)", zIndex: 0 },
        { transform: "translateX(-6px)" },
      ], { duration: 1840, delay: i * -920, easing: "ease-in-out", iterations: Infinity });
    });
  }

  const timer = setTimeout(() => {
    for (const blue of [true, false]) {
      const dot = document.createElement("span");
      const colors = blue ? "#b6c5ff,#3c53cf" : "#ffddac,#dc7139";
      dot.style.cssText =
        "position:absolute;width:8px;height:8px;border-radius:50%;" +
        "box-shadow:inset 0 1px 1px #ffffffb5,0 1px 4px #24192344;" +
        `background:linear-gradient(152deg,${colors});transform:translateX(${blue ? -6 : 6}px);`;
      dots.appendChild(dot);
    }
    show(dots);
    if (!dots.isConnected) return;
    paint();
    reduced.addEventListener("change", paint);
  }, 350);

  return () => {
    clearTimeout(timer);
    reduced.removeEventListener("change", paint);
    for (const animation of dots.getAnimations({ subtree: true })) animation.cancel();
    dots.remove();
  };
}
