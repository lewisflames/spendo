import { expect, test } from './fixtures';
import { openVisit, ROUTES } from './routes';
import { SCHEDULES } from './screenshots/demo-book';

const SCHEDULED = ROUTES['/scheduled'][0];

test('keeps Post in the row when due and the rest in the row menu', async ({ page }) => {
  const gym = SCHEDULES.find((s) => s.name === 'Gym')!;
  await openVisit(page, {
    ...SCHEDULED,
    mocks: {
      set_schedule_active: { ...gym, active: true },
      skip_schedule_occurrence: '2026-11-20'
    }
  });

  // Electricity is overdue and Monthly pass due today; Rent waits for November.
  await expect(page.getByRole('button', { name: 'Post Electricity' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Post Monthly pass' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Post Rent' })).toHaveCount(0);

  await page.getByRole('button', { name: 'Actions for Gym' }).click();
  await expect(page.getByRole('menuitem', { name: 'Skip next occurrence' })).toHaveCount(0);
  await page.getByRole('menuitem', { name: 'Resume' }).click();
  await expect(page.getByText('Resumed “Gym”')).toBeVisible();
  await expect(page).toHaveURL(/\/scheduled$/);

  await page.getByRole('button', { name: 'Actions for Monthly pass' }).click();
  await page.getByRole('menuitem', { name: 'Skip next occurrence' }).click();
  await expect(page.getByText(/Skipped “Monthly pass”/)).toBeVisible();

  await page.getByRole('button', { name: 'Actions for Rent' }).click();
  await expect(page.getByRole('menuitem', { name: 'Edit' })).toHaveAttribute(
    'href',
    '/scheduled/sched-rent/edit'
  );
});

test('a completed schedule offers only Edit', async ({ page }) => {
  await openVisit(page, SCHEDULED);
  await page.getByRole('button', { name: 'Actions for Sofa instalments' }).click();
  await expect(page.getByRole('menuitem')).toHaveText(['Edit']);
});
