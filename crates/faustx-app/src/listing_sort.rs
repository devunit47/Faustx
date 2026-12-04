use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ListingSortColumn {
    #[default]
    Price,
    Level,
    Listed,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SortDirection {
    #[default]
    Ascending,
    Descending,
}

impl SortDirection {
    pub const fn arrow(self) -> &'static str {
        match self {
            Self::Ascending => "▲",
            Self::Descending => "▼",
        }
    }

    pub fn compare<T>(
        self,
        left: Option<T>,
        right: Option<T>,
        cmp: impl FnOnce(&T, &T) -> Ordering,
    ) -> Ordering {
        match (left, right) {
            (Some(left), Some(right)) => match self {
                Self::Ascending => cmp(&left, &right),
                Self::Descending => cmp(&right, &left),
            },
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        }
    }

    pub fn range_end<T>(self, (min, max): (T, T)) -> T {
        match self {
            Self::Ascending => min,
            Self::Descending => max,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ListingSort {
    pub column: ListingSortColumn,
    pub direction: SortDirection,
}

impl ListingSort {
    pub fn select(&mut self, column: ListingSortColumn) {
        self.direction = if self.column == column {
            match self.direction {
                SortDirection::Ascending => SortDirection::Descending,
                SortDirection::Descending => SortDirection::Ascending,
            }
        } else {
            match column {
                ListingSortColumn::Price => SortDirection::Ascending,
                ListingSortColumn::Level | ListingSortColumn::Listed => SortDirection::Descending,
            }
        };
        self.column = column;
    }
}
