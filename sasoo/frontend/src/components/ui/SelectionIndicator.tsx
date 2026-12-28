import { motion, useReducedMotion } from 'motion/react';

interface SelectionIndicatorProps {
  id: string;
  className: string;
  instant?: boolean;
}

export default function SelectionIndicator({ id, className, instant = false }: SelectionIndicatorProps) {
  const reduceMotion = useReducedMotion();
  const skipMotion = instant || Boolean(reduceMotion);

  return (
    <motion.span
      aria-hidden="true"
      data-motion-selection
      layoutId={skipMotion ? undefined : id}
      initial={false}
      transition={{ duration: skipMotion ? 0 : 0.16, ease: [0.23, 1, 0.32, 1] }}
      className={`pointer-events-none absolute inset-0 ${className}`}
    />
  );
}
