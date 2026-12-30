// Adapted from Amicro (MIT) — https://github.com/Subhan-code/Amicro--Micro-transitions-
// Axis 14 B: crisp <= 180ms deceleration with capped stagger and zero overshoot.
import { motion, useReducedMotion } from 'motion/react';
import type { ReactNode } from 'react';

interface CascadeInProps {
  index: number;
  children: ReactNode;
}

const MAX_STAGGER_INDEX = 2;
const STAGGER_STEP_S = 0.02;

export default function CascadeIn({ index, children }: CascadeInProps) {
  const reduceMotion = useReducedMotion();
  if (reduceMotion) return <>{children}</>;

  const delay = Math.min(Math.max(index, 0), MAX_STAGGER_INDEX) * STAGGER_STEP_S;

  return (
    <motion.div
      initial={{ opacity: 0, y: 6 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ duration: 0.16, ease: [0.23, 1, 0.32, 1], delay }}
    >
      {children}
    </motion.div>
  );
}
