import { motion, useReducedMotion } from 'motion/react';

interface SelectionIndicatorProps {
  id: string;
  className: string;
  instant?: boolean;
}

export default function SelectionIndicator({ id, className, instant = false }: SelectionIndicatorProps) {
  const reduceMotion = useReducedMotion();

  return (
    <motion.span
      aria-hidden="true"
      data-motion-selection
      layoutId={reduceMotion ? undefined : id}
      initial={false}
      transition={{ duration: instant || reduceMotion ? 0 : 0.18, ease: [0.77, 0, 0.175, 1] }}
      className={`pointer-events-none absolute inset-0 ${className}`}
    />
  );
}
