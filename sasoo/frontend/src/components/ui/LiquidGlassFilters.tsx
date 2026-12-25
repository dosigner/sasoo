import { useEffect, useRef } from 'react';

const MAP_WIDTH = 128;
const MAP_HEIGHT = 64;

/**
 * Chromium(Electron) 전용 실시간 Liquid Glass 굴절 SVG 필터.
 *
 * 부드러운 볼록 베벨(가장자리 굴절 · 중앙 평탄) 변위 맵을 오프스크린 캔버스로
 * 한 번 생성해 <feImage>에 주입한다. 중앙을 평탄하게 비워 두어 팝오버·런처·저장바
 * 안의 글자 가독성을 유지하면서도 테두리에서 배경이 미세하게 휘어지는 유리 질감을 만든다.
 *
 * jsdom 테스트 환경이나 2D canvas 미지원 환경에서는 안전하게 no-op으로 빠져
 * 일반 backdrop-filter 블러 + 림라이트 폴백을 사용한다.
 */
export default function LiquidGlassFilters() {
  const imageRef = useRef<SVGFEImageElement | null>(null);

  useEffect(() => {
    const imgEl = imageRef.current;
    if (!imgEl || typeof document === 'undefined') return;

    // Only activate SVG url() backdrop refraction on Chromium/Blink engines where it renders live.
    const ua = typeof navigator !== 'undefined' ? navigator.userAgent : '';
    const isChromium = /Chrome|Chromium|Electron/i.test(ua);
    if (!isChromium) return;

    try {
      const canvas = document.createElement('canvas');
      canvas.width = MAP_WIDTH;
      canvas.height = MAP_HEIGHT;
      const ctx = canvas.getContext('2d');
      if (!ctx) return;

      const imageData = ctx.createImageData(MAP_WIDTH, MAP_HEIGHT);
      const data = imageData.data;

      for (let y = 0; y < MAP_HEIGHT; y++) {
        const ny = (y / (MAP_HEIGHT - 1)) * 2 - 1;
        for (let x = 0; x < MAP_WIDTH; x++) {
          const nx = (x / (MAP_WIDTH - 1)) * 2 - 1;
          // Edge-weighted bevel: flat center for readable text, smooth refractive rim.
          const edgeX = Math.sign(nx) * Math.pow(Math.abs(nx), 2.9);
          const edgeY = Math.sign(ny) * Math.pow(Math.abs(ny), 2.5);
          const idx = (y * MAP_WIDTH + x) * 4;
          data[idx] = Math.round(128 + edgeX * 106); // R -> X displacement
          data[idx + 1] = Math.round(128 + edgeY * 106); // G -> Y displacement
          data[idx + 2] = 128;
          data[idx + 3] = 255;
        }
      }

      ctx.putImageData(imageData, 0, 0);
      const dataUrl = canvas.toDataURL('image/png');
      imgEl.setAttribute('href', dataUrl);
      document.documentElement.dataset.lgRefract = 'true';
    } catch {
      // Fall back silently to standard backdrop-filter blur.
    }

    return () => {
      delete document.documentElement.dataset.lgRefract;
    };
  }, []);

  return (
    <svg
      width="0"
      height="0"
      aria-hidden="true"
      focusable="false"
      className="pointer-events-none absolute h-0 w-0 overflow-hidden"
    >
      <defs>
        <filter
          id="sasoo-lg-pill"
          x="-8%"
          y="-8%"
          width="116%"
          height="116%"
          colorInterpolationFilters="sRGB"
        >
          <feImage ref={imageRef} result="dispMap" preserveAspectRatio="none" />
          <feDisplacementMap
            in="SourceGraphic"
            in2="dispMap"
            scale="9"
            xChannelSelector="R"
            yChannelSelector="G"
            result="refracted"
          />
          <feGaussianBlur in="refracted" stdDeviation="1.6" />
        </filter>
      </defs>
    </svg>
  );
}
