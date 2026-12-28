// Adapted from Amicro (MIT) — https://github.com/Subhan-code/Amicro--Micro-transitions-
// Axis 14 B: calm, crisp <= 180ms deceleration without bouncy overshoot.
import { motion, useReducedMotion } from 'motion/react';

interface ArcCardsProps {
  hovered: boolean;
  className?: string;
}

const ANGLE = 14;
const GAP = 18;
const Y_OFFSET = 4;
const CENTER = 2;

export default function ArcCards({ hovered, className = '' }: ArcCardsProps) {
  const reduceMotion = useReducedMotion();
  const active = hovered && !reduceMotion;

  return (
    <div className={`pointer-events-none relative flex h-18 w-[3.4rem] items-center justify-center ${className}`}>
      {[0, 1, 2, 3, 4].map((i) => {
        const dist = i - CENTER;
        let y = 0;
        if (active) {
          if (Math.abs(dist) === 2) y = Y_OFFSET;
          else if (Math.abs(dist) === 1) y = -0.2 * Y_OFFSET;
          else y = -Y_OFFSET;
        }
        return (
          <motion.div
            key={i}
            animate={{
              rotate: active ? dist * (ANGLE / CENTER) : 0,
              x: active ? dist * (GAP / CENTER) : 0,
              y,
              scale: 1,
            }}
            transition={reduceMotion ? { duration: 0 } : { duration: 0.16, ease: [0.23, 1, 0.32, 1] }}
            style={{ zIndex: 3 - Math.abs(dist), originX: 0.5, originY: 1 }}
            className="absolute inset-0 rounded-lg border border-border bg-surface-hover shadow-[0_4px_10px_-2px_rgba(0,0,0,0.15)]"
          />
        );
      })}
    </div>
  );
}
